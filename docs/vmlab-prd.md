# vmlab — Product Requirements Document

**Status:** Draft v1
**Date:** 2026-06-12
**Depends on:** WCL (spec complete, implemented), Jarrah (assumed complete before this PRD is executed)

---

## 1. Overview

vmlab is a single-host virtual machine lab orchestrator. It defines **labs** — named groups of VMs and virtual networks — declaratively in WCL, builds and manages reusable **templates** (the Vagrant-box analogue), and drives lab automation through **Jarrah scripts** that can interact with guests at every level: power state, snapshots, keystrokes and mouse input, screenshot capture with image matching and OCR, and command execution and file transfer via the vmlab guest agent (`vmlab-agent`, a virtio-serial channel).

A two-tier daemon system owns all runtime state: a per-user **supervisor** manages lab lifecycle, the template store, and cross-lab/cross-host networking, and spawns one **lab daemon** per running lab that owns that lab's QEMU processes, network fabric, and state — so labs are fault- and contention-isolated from each other. The CLI is a client of both tiers; Jarrah scripts are written against a clean lab/VM API and are never aware of the daemons' existence.

vmlab runs machines on QEMU/KVM, driven directly over QMP — no libvirt — and, per machine, on vmlab-hv, its own hypervisor, as that grows (§22). Hosts are Linux, with **WSL2 explicitly supported as a first-class host environment**, which constrains the networking design (see §9).

### 1.1 Goals

- Reproducible multi-VM labs defined in a single `vmlab.wcl` file, validated by WCL schema before anything touches QEMU.
- Template building with the same automation machinery used for provisioning — boot an installer ISO, drive it with keystrokes and screen matching, seal, store.
- A scripting surface (Jarrah) rich enough to fully automate guests that have no automation hooks of their own — i.e. screen-driven automation as a first-class capability, not a fallback.
- A self-contained virtual network stack — switching, DHCP, DNS, routing, NAT, port forwarding, traffic filtering and redirection — that requires no root privileges and no host network configuration, and works identically on bare Linux and WSL2.
- Sensible zero-config defaults: a lab with no network declarations still gets working networking, addressing, and name resolution.

### 1.2 Non-goals

- **Performance.** The userspace network fabric will not approach tap/bridge throughput. Acceptable for v1; vhost-user or tap backends are future optimisations.
- **Multi-host scheduling.** vmlab runs VMs on one host. The only cross-host feature is attaching a network segment to a peer daemon (§9.4); placing or migrating VMs across hosts is out of scope.
- **Multi-tenancy.** Members of `vmlab` trust each other with their guests. Each can read, replace and delete shared templates. Shared login passwords must be unique to the template. Guest input and pulled templates are untrusted.

  *Unfinished, off by default:* server mode (§23) amends this. A server may
  have a few users who trust each other, each with their own account and their
  own daemons, and one network port. vmlab keeps their labs apart by the
  accounts of the system. It still has no roles, no shared labs and no limits
  per person, and is no service for users who do not trust each other. Without
  server mode the rule above holds unchanged.

  Guest-to-host channels must validate messages and bound resource use. Shares must confine guest access to the declared host directory and enforce read-only declarations. Pulled templates, including their metadata and disk contents, must be treated as untrusted input rather than authority to access host resources. This does not isolate X11 shared apps from the host desktop: opting into the X11 app-share transport grants the desktop access described in ADR-0016, and a guest cannot opt in for the user (§20.1).
  Declaring a synced workspace authorizes the guest to edit host content
  under the declared root (§19.6). Guest messages and paths still require
  validation.
- **libvirt compatibility.** No domain XML, no virsh interop.
- **Hypervisors other than QEMU/KVM and vmlab-hv.** vmlab runs machines on QEMU and, machine by machine, on its own hypervisor vmlab-hv (§22, ADR-0021); it does not drive Xen, Hyper-V, VirtualBox, cloud-hypervisor or any other.

---

## 2. Concepts

| Term | Definition |
|---|---|
| **Lab** | A named group of VMs and segments defined in one `vmlab.wcl`, brought up and torn down as a unit. |
| **Template** | A reusable, sealed base image (qcow2 + metadata) stored in the local template store, keyed by `arch + name + version`. The Vagrant-box analogue. |
| **VM** | An instance in a lab, created as a linked clone (qcow2 backing file) of a template. Disposable by default. |
| **Segment** | A named L2 network. Implemented as a virtual switch inside its owning daemon — the lab daemon for lab segments, the supervisor for global ones. Per-lab by default; declarable as `global` to span labs (and hosts). |
| **Provision script** | A Jarrah script listed in `vmlab.wcl`, run during `vmlab up` after its VMs are ready. Receives a lab handle. |
| **Handler** | A Jarrah function bound to a daemon event (lifecycle, error, disk-space) for a lab or VM. |
| **Guest OS profile** | A named bundle of hardware defaults (firmware, machine type, devices) applied to a VM or template. |
| **Ready** | A VM is *ready* when its vmlab guest agent answers its handshake. `vmlab up` returns once every machine has started, every machine something waits on (a first-boot, a provision or playbook, a dependent) is ready, and all provision scripts have completed; a machine nothing waits on may still be booting (§7.2). `vmlab up --wait` also waits until every machine it brought up is ready. |
| **Dev machine** | A machine marked `@dev`: a machine with a synced workspace (§19). VM or container, Windows or Linux — one contract for both. |
| **Workspace** | A dev machine's source tree: a guest-local working copy of a canonical host directory, kept in step by vmlab's syncer (§19.6). Not a `share {}`. |
| **Login** | A labelled identity declared on a machine or inherited from its template: an account, its secret, and whether it is elevated. Inherited logins are never the default identity (§19.2). |
| **Instance** | A lab file run under the effective name `<declared>-<instance>` rather than its declared name, so one lab file can run from two directories at once (§3.2). |

---

## 3. Architecture

vmlab is a two-tier daemon system: one **supervisor** per user, one **lab daemon** per running lab.

```
┌─────────────┐ discover  ┌─────────────────────────────────────────┐
│  vmlab CLI  │ ────────► │          vmlabd (supervisor)            │
└──────┬──────┘           │  lab lifecycle · lab registry           │
       │                  │  global segments · cross-host peering   │
       │ direct           │  template store writes · host watchdogs │
       │ (lab ops)        │  event aggregation                      │
       ▼                  └───────────────┬─────────────────────────┘
┌──────────────────────────────┐          │ spawn/reap · segment trunks
│   lab daemon (one per lab)   │ ◄────────┴──────┐
│ ┌──────────┐ ┌─────────────┐ │   ┌─────────────┴────────────────┐
│ │lab state │ │ net fabric  │ │   │  lab daemon (another lab)    │
│ │ manager  │ │ switch·DHCP │ │   └──────────────────────────────┘
│ └────┬─────┘ │ DNS·NAT·etc │ │
│      │ QMP   └──────┬──────┘ │
└──────┼──────────────┼────────┘
       ▼              ▼ unix socket netdevs
 ┌──────────┐   ┌──────────┐
 │ QEMU VM  │...│ QEMU VM  │
 └──────────┘   └──────────┘
```

- **Supervisor (`vmlabd`).** One per user, started by systemd or on demand. Owns: spawning a lab daemon on `up` and reaping it on a full `down` (no machines named, or `vmlab lab stop`) and on `destroy`, which releases the lab's name — a partial `down`, a `vm stop` or a failed `up` leave the daemon up with machines stopped (see §7.1 for how the next `up` keeps it from running a stale lab file); the registry of running labs (name → root, socket, pid, state); **global segments** (§9.2) — shared switches live here, with lab daemons attached as trunk ports; cross-host peering; serialised writes to the template store (pulls, builds, imports — so concurrent labs can't corrupt it; reads are lock-free); host-level watchdogs (`host.disk_low`); and an aggregated event stream across all labs. A lab name — the effective name of §3.2 — is unique within this host registry. `lab.ensure` and `lab.restart` refuse a name already registered at another canonical root with a `conflict` error naming that root and the steps that release the name — a full `vmlab down` there, or `vmlab lab stop <name>` from anywhere (the way out when that directory is gone) — or renaming this lab. The CLI verbs that reach a lab's daemon without `lab.ensure` — `status`, `down`, `destroy`, `console`, `dev sync` — check the registered root first and refuse with the same conflict (exit 5), so a second checkout declaring the same name can neither read nor stop nor destroy the first one's lab. Startup ends at the first successful ping. If the daemon exits before then or fails to answer within 120 seconds, the supervisor reaps it (killing it on timeout), releases the name and reports a startup error without a crash event. If a running lab daemon dies unexpectedly, the supervisor detects it, emits `lab.daemon_crashed`, and marks the lab failed — it does not silently restart it.
- **Lab daemon.** One per running lab, owning everything lab-scoped: that lab's QEMU processes, QMP and guest-agent channels, lab-local segments and their DHCP/DNS/routing/rules, clones and snapshots, lab state, and lab events (forwarded up to the supervisor's aggregate stream). A lab daemon's failure is contained to its lab; other labs and the supervisor are unaffected.
- **CLI.** Connects to the supervisor for discovery and host-scoped verbs (template store, `status` across labs, daemon control), then talks **directly** to the relevant lab daemon's socket for lab-scoped operations — no proxying in the hot path. **It drives only daemons of its own build.** The daemons outlive the `vmlab` that started them, so a vmlab installed over a running one meets daemons of the build before; the wire carries no protocol version by which two builds could be judged compatible, so the build is the unit. On connecting, the CLI asks the supervisor and the lab daemon for their build (`version`: the crate version plus the git revision it was built from, `0.31.0+1a2b3c4`, so two developer builds of one version are told apart) and refuses one that differs from its own — naming both builds and the one fix, `vmlab daemon stop` then retry — rather than meeting the difference later as a `vmlab.wcl` digest that "changed" or anything else two builds disagree on. A daemon too old to answer `version` is refused the same way. `vmlab daemon stop` and `daemon status` are exempt, being how an old daemon is stopped and seen; `vmlab lab list` lists a lab of another build from the registry alone.
- **Jarrah runtime.** Executes **inside the lab daemon** — it must react to events and co-locating it with the lab's state and event stream keeps everything in one place. The script-facing contract is unchanged: scripts get the lab/VM API (§10) and remain daemon-unaware.
- **QEMU.** One process per VM, launched by its lab daemon with `-qmp`, the `vmlab.agent.0` virtio-serial channel, VNC display, and one stream-socket netdev per NIC into the lab daemon's switch.

The supervisor and lab daemon save `labs.json` and `.vmlab/state.json` by
syncing a temporary file, atomically replacing the previous file, then
syncing its directory. If the supervisor cannot persist a new registration,
it reaps the child and reports a startup error. For later registry write
failures it logs the error, keeps tracking daemons in memory and writes the
full registry on the next change. A restart before then may read stale state.

**Server mode (unfinished, off by default).** With §23 the CLI may run on
another machine than the daemons. The two tiers stay as they are: a program of
the user's account on the server starts that server's own `vmlab`, and this CLI
drives the supervisor and the lab daemons of its own build as described here.
A port service and one link daemon per account are added in front of them.

### 3.1 Sockets and protocols

The machine install shares templates. Control sockets, state and lab
registries remain private to each account, including members of `vmlab`.

All control sockets are unix domain sockets under `$XDG_RUNTIME_DIR/vmlab/` (without the variable under `/run/user/<uid>/vmlab/`, and where that is missing under `/tmp/vmlab-<uid>/`): `vmlabd.sock` for the supervisor, `labs/<lab>/control.sock` per lab daemon (plus per-VM QMP/agent/NIC/VNC sockets in the same lab directory). A lab or machine path component whose longest socket would not fit in `sun_path` is replaced by `_` and 12 hex characters of the name's SHA-256; `_` cannot begin a DNS label, so a hashed component never collides with a name. The CLI↔daemon wire protocol (framing, request/response/event shapes) is an implementation detail but must support request/response commands, a subscribable event stream, and streamed output for long operations (template builds, provision runs). Supervisor↔lab-daemon control uses the same protocol.

*Unfinished, off by default:* with server mode (§23) these sockets stay local
and private to their user. Clients on other machines do not reach them. They
reach one TCP port of the port service, whose own local socket
`/run/vmlab-port/accounts.sock` is the only one that accounts share. The wire
protocol of this section does not cross the network.

**Segment trunks.** A lab daemon attaches to a supervisor-hosted global segment over a frame-forwarding trunk connection (unix socket locally). The **same trunk protocol over TCP** is what connects two supervisors for cross-host segments (§9.2) — one mechanism, two transports. A frame on a trunk carries the class of the switch port it entered the segment on (service, guest, or isolated guest), so the switch at the far end applies port isolation (§9.1) to it as to a frame of its own ports.

**Daemon lifetime.** Before auto-starting a supervisor, the CLI checks for an existing one. Once connected, it allows 60 seconds for `ping` and `version` together and reports the wait once on stderr after 10 seconds. While `ping` returns `conflict` during shutdown, the CLI keeps checking without a total teardown deadline. A timeout or broken ping fails the command and names `vmlabd.log`. A newly spawned supervisor has 60 seconds to answer its first ping. Several commands can start one at the same time: the lock beside the socket lets one supervisor live, and every command waits for that one.

The CLI auto-starts the supervisor in a dedicated transient systemd user scope when it can. Lab daemons and their machines inherit that scope, so stopping the unit that ran `vmlab up` leaves them running. If the scope cannot be started, the CLI starts the supervisor directly. The supervisor still detaches from the terminal session, but the daemons remain in the starter's cgroup and can be stopped with it. A systemd scope lasts only as long as its user manager is running.

The user unit `vmlab-daemon.service` runs `vmlab daemon start`, which is the same start, so a stop or a restart of the unit stops no lab. Its text is `build/vmlab-daemon.service`. Installed once for the machine and enabled for all users, it gives each member of the group `vmlab` a supervisor of their own, at the boot for accounts with lingering and at the login for others. Without systemd, or without the unit, the first command starts the supervisor. `vmlab daemon status` and `vmlab doctor` say what started it and whether it starts with the machine. No lab starts by itself.

SIGTERM, SIGINT or SIGHUP starts orderly shutdown of a lab daemon. The supervisor takes such a signal as a restart: it stops its template builds and exits, and leaves every lab daemon and its machines running for the next supervisor to adopt (issue #2507). Only `vmlab daemon stop` releases every lab before the supervisor exits. A second such signal during teardown forces daemon exit with status 128 plus the signal number. A managed `vmlab-hv` defers the first of these signals while its launching daemon remains its parent, so a scope stop leaves time for guest shutdown. Another termination signal or loss of that parent ends the deferral.

### 3.2 Lab identity and instances

**The name a lab runs under is its host-global runtime identity** (ADR-0011): the registry, runtime and state directories, sockets, process markers, generated MACs, guest DNS names (`<vm>.<lab>`), `[lab/]vm` references and events all key on it. It is the declared name unless the directory runs the lab as an **instance**, whose effective name is `<declared>-<instance>`. The CLI resolves the instance, first match wins:

1. `--instance <id>`, a global flag on every verb; an empty value means none;
2. `VMLAB_INSTANCE`; set but empty means none;
3. the name of the linked git worktree the lab root is in — its `.git` is a file `gitdir: <repo>/.git/worktrees/<name>` — read without the git binary. A main worktree, a submodule (`.git/modules/…`) or no git means none.

The instance is slugged by lowercasing it, replacing each run of characters outside `[a-z0-9]` with one `-`, and trimming leading and trailing hyphens. An instance with no letter or digit is an error. If slugging changes the ID, the declared lab name contains a hyphen, or the result would exceed 63 characters, the effective name appends six hex characters hashed from the declared name and original ID (`<declared>-<slug>--<hash6>`). It shortens the slug to fit when needed and reports an error if the declared name leaves no room. `vmlab validate` validates the declared name, then applies the instance, and reports the effective name. The lab daemon starts with the effective name and accepts the declared name or `<declared>-<something>`. The §3 conflict rule applies to roots that resolve to the same effective name.

An instance renames the lab, not its file: a fixed `host_port` (§9.8, §18) — an omitted one is picked free per instance, so two instances of one file declare their forwards without one — an explicit `nic { mac }` on a global segment, GPU `passthrough` and template builds declared in the lab file still collide between two instances of one file. Global segments are shared by design, except for a worktree lab built on a freeze (§21.4); lab-local segments, subnets included, do not collide.

## 4. File and directory layout

| Path | Contents |
|---|---|
| `<repo>/vmlab.wcl` | The lab definition. Located by walking up from cwd, like git. |
| `<repo>/.vmlab/` | Lab-local working data: linked-clone qcow2s, snapshot data, built floppy/ISO images, screenshots, downloaded artefacts cache, and in a main checkout any freeze (`freeze/`, `worktree.json`, §21). Safe to delete when the lab is down, unless a worktree lab backs onto its freeze. Should be gitignored. |
| `~/.local/share/vmlab/templates/<arch>/<name>/<version>/` | Template store: sealed qcow2 + `template.wcl` metadata. The private one of the account where the machine has a shared store (§6.2). |
| `/usr/local/bin/` | Links through `/usr/local/lib/vmlab/current` to the CLI, hypervisor, viewer and config-weave. |
| `/usr/local/lib/systemd/user/vmlab-daemon.service` | Supervisor user unit for members. |
| `/var/lib/vmlab/templates/` | The template store that the members of the group `vmlab` share, where it exists (§6.2, ADR-0024). `root:vmlab`, 2770. |
| `~/.local/state/vmlab/` | Daemon state, per-lab and per-VM logs (JSON lines), event history. |
| `$XDG_RUNTIME_DIR/vmlab/` | `vmlabd.sock` (supervisor) and `labs/<lab>/` directories holding each lab daemon's control socket and per-VM QMP/agent/NIC/VNC sockets. |
| `/var/lib/vmlab-port/`, `/run/vmlab-port/` | *Unfinished (§23), server only:* the key of the server and the list of paired clients (0700), and the socket for the accounts. |
| `~/.config/vmlab/servers/` | *Unfinished (§23), client only:* for each server its address, its public key and the client's private key, which lab folder uses which server, the accepted paths outside of a lab folder, and the paths that running labs use. |
| `~/.local/state/vmlab/clients/<number>/root/`, `~/.local/share/vmlab/clients/<number>/labs/` | *Unfinished (§23), server only:* the FUSE mount of a client's folders, and the state directories of the labs that run from it. |

`install.sh` requires cosign v2.6.1 and a release key signature over
`SHA256SUMS` by default. Legacy CI signatures are ignored. The explicit
`--insecure-skip-signature` opt-out retains asset checksum checks.
Publication checks the guest, hypervisor and system archive checksum files.
Every new release requires the overseer's signature.

All XDG paths respect the corresponding environment variables.

vmlab looks for its parts in its own install first: beside the folder `bin` of
its real path, in `guest/` (kernels, agents, firmware), `hv/bin/` (vmlab-hv and
the viewer) and `config-weave/`. Only an explicit setting comes before that:
`VMLAB_GUEST_ASSET_DIR`, `VMLAB_CONFIG_WEAVE_DIR` or the host config. The places outside come after it:
`/usr/share/vmlab/guest` and the data folder for the guest files, `PATH` for
vmlab-hv, `~/.local/share/config-weave/bin` for config-weave. Only an install
for the whole machine (ADR-0024, unfinished) has these folders.

**Install for the whole machine** (ADR-0024, unfinished: no release has it yet).
When the signed `SHA256SUMS` of a version lists `vmlab-system-<version>.tar.gz`,
`install.sh` installs that version once for all accounts, as root, which it
becomes through `sudo`. Each version is one folder below `/usr/local/lib/vmlab`
with vmlab, vmlab-hv, the guest files and config-weave, and one link there
chooses the version in use. Root downloads and checks everything again itself
and takes no file, path or variable from the account. The script makes the
group `vmlab` and the shared template store, adds the calling account (or the
one of `--user NAME`, which also works alone), enables the daemon's unit for the
members, and gives the helper of the fast path its two capabilities without a
question (`--no-fastpath` leaves them off). Where the host cannot do that (WSL
2, a `nosuid` mount, no `setcap`) it warns and goes on. An update stops no
daemon: each goes on with its own version until its account restarts it.
`--uninstall` removes the programs, and the shared templates and the group only
after a yes for each. `--bin-dir`, `--guest-dir` and `--no-guest` are refused.
Older releases default to `~/.local/bin` and `~/.local/share/vmlab/guest`. The
rules are in `docs/plans/machine-install/DESIGN.md`, section 9.

`install.sh --fetch ASSET` saves the verified asset under its own name in the
current directory and refuses any existing entry. During installation, a
separate process cleans up the binary and fast-path staging directories if
the worker copying or granting the files dies.

Unless `--no-guest` is set, an existing guest directory must be owned by
the installer account and have the expected bundle layout. The installer
stages the replacement before changing either binary. A download failure
leaves the previous installation intact. With no guest directory, a failed
guest download allows a binary-only install with a warning.

The installer moves the old guest directory aside and removes the old
fast-path helper before publishing the CLI. An interruption can leave the
new CLI without either component. Recovery restores the old guest bundle
only if the CLI has not changed. Otherwise it reports the backup path.

### Host configuration

`~/.config/vmlab/config.wcl` imports `<vmlab-host.wcl>` and holds host-specific
settings in at most one `host {}` block. An absent file selects defaults.
A present path must resolve to a readable regular file. Each entry in
`trusted_template_repositories` must name an explicit registry and an untagged
repository or namespace ending in `/`. Wildcards are invalid.

The lab daemon compares the parsed host settings and guest profile set with
its startup copies. Status reports only a `host_stale` flag for this check,
including when either input cannot be loaded. On a change, the boot and pull
verbs of §7.1 replace an idle daemon. They refuse while machines, downloads
or other work keep it busy. Finish the work and run `vmlab down` for a live
lab before retrying. A live lab-file reload cannot change these inputs.
VM launch and template repository trust checks reject a host configuration
that has changed since lab startup.

Values of Apple's that a macOS guest needs and vmlab cannot ship go in one
block of the host config, `host { apple { … } }`, never in a lab file, a
profile or a template. Each is optional, validated and without a default, and
errors and logs say only whether it is set. vmlab-hv gets them in the machine
description, through the private pipe. `smc_osk` is the Apple SMC key;
`host.apple_smc_osk`, its old place, still works with a deprecation warning,
and both at once are an error. `pmp_clpc_name` is the PMP device name that
macOS's CLPC asks for on the M1 machine, exactly 3 printable ASCII characters:
every `macos-m1` VM on the host gets it, and unset the second CPU cluster stays
idle, which vmlab-hv logs once at boot. A snapshot records only whether it was
set; a restore takes it from the host config again. `dcp_interface` is a value
of the display firmware of macOS 27.3.1; it may stay empty, and 27.3.1 then has
no display. `scripts/macos-image-keys.pl` writes both values (§22.9). A block
`image_key "<release>" "<image>" { key = "…" }`, any number of them, holds the
key of one encrypted image of a macOS restore image (32 bytes in base64; the
same labels twice are an error, unknown ones are not). Only a macOS template
build reads it (§22.9), and vmlab-hv never gets it.

`smc_osk` has no default and accepts only an inline
string of exactly 64 printable ASCII characters. Obtain it from your own Apple
hardware using the public `smc_read` approach to read `OSK0` then `OSK1`, and
concatenate the values without a separator. vmlab neither ships nor downloads
the key. Keep this file private and out of version control. See the manual's
host-config reference, "Apple SMC OSK".

Validation refuses any machine resolving `apple_smc = true` without this key.
`up` checks all targets after template pulls and before any machine boots;
launch checks again and reads the current host configuration. The key is not
template or OCI metadata. QEMU receives it as a device option; launch headers,
emulator output, startup errors and debug launch dumps redact it. Host users
permitted to inspect QEMU's process arguments can still read it.

---

## 5. Configuration model (`vmlab.wcl`)

> **⚠ Binding note — syntax.** All WCL fragments in this document sketch *intent only*. The exact syntax — block forms, attribute names where they collide with WCL conventions, schema declarations — must follow the WCL spec and its native schema system. The implementer should treat the semantics described here as the contract and derive the surface from the WCL spec. The same applies to every Jarrah fragment: the API binds to the Jarrah spec's actual function/type/module syntax.

A lab file declares, at minimum, a lab name and one or more VMs. Everything else has defaults.

Lab and template definition files require a top-level `import <vmlab.wcl>`.
Host and profile files require `import <vmlab-host.wcl>` and
`import <vmlab-profile.wcl>` respectively. Only declarations in the entry
file count. Quoted disk imports resolve relative to the importing file.
Every target must resolve to a regular file within the entry file's directory
tree, including absolute paths, symbolic links and imports from other files.

Illustrative sketch:

```
lab "ad-lab" {

  segment "corp" {
    subnet  = "10.50.0.0/24"          # optional — auto-allocated if omitted
    dns     { server = "10.50.0.10" } # hand out the DC as DNS instead of the daemon
    routes  { "10.60.0.0/24" via "10.50.0.254" }
  }

  segment "dmz" { }                   # zero-config: auto subnet, daemon DHCP+DNS

  vm "dc01" {
    template = "x86_64/windows-server-2025"   # arch required; latest version
    profile  = "windows-server"       # usually inherited from template
    cpus     = 4
    memory   = 8GiB

    nic { segment = "corp"  ip = "10.50.0.10" }   # static → DHCP reservation
  }

  vm "client01" {
    template   = "x86_64/windows-11@26100.1"  # version pin
    depends_on = ["dc01"]
    nic { segment = "corp" }           # dynamic lease
  }

  vm "buildbox"  {
    template = "x86_64/linux-modern"
    nic { nat = true }                 # internet egress only, no segment to declare

    # Configuration steps live in the machine they configure, and run in the
    # order they appear here once it is ready.
    provision "scripts/setup.jrh" { }
    playbook "playbooks/baseline" {
      play = "baseline"
      var "tz" { value = "UTC" }       # tz = UTC in the run's --var-file, for this machine only
    }
  }

  vm "airgapped" { template = "x86_64/windows-11" }    # no nic blocks = no network at all

  vm "installtest" {
    template = "scratch"               # no backing image: blank disk, OS install testing
    arch     = "x86_64"
    profile  = "windows-11"
    disk     = 80GiB
    cdrom    = "./isos/win11-build.iso"
  }

  vm "router" {
    template = "aarch64/linux-router@1.2"     # full arch/name@version form
    nic { segment = "corp" ip = "10.50.0.254" }
    nic { segment = "dmz" }
  }

  on "vm.crashed"    run "scripts/collect-dumps.jrh"
  on "host.disk_low" run "scripts/alert.jrh"
}
```

### 5.1 Validation

Configuration steps target structurally: `provision {}` and `playbook {}` are declared *inside* the `vm {}` or `container {}` they configure, so the machine is the target and there is nothing to cross-reference. A machine's steps run in the order its blocks appear, once it is ready. Different machines provision in parallel; `depends_on_provision` (§7.2) is the only thing that orders one machine's steps after another's. A `playbook {}` may carry `var "<name>" { value = "…" }` children, passed to config-weave for that machine's run only — the mechanism for giving one play different settings per machine. They travel in a `--var-file` written for the run into a private guest directory (`0700`, or SYSTEM and Administrators only on Windows) and removed after it, never on the guest command line, where the process list and any error quoting the command would show them. A `var` marked `secret = true` travels in a second file in the same directory, passed as `--secret-var-file`, so config-weave scrubs it from everything it writes itself, its `--log-file` included. A binary without that flag (config-weave before 0.12.2, judged from the `version` probe each run already makes, else from `--help`) gets every variable in the one `--var-file`, and the run prints one line naming the release needed. Either way, vmlab replaces a secret's value with `***` in everything it emits for the run — CLI output, the lab log, `playbook.op.*` events, the run report, errors and `vmlab playbook list` — in both its spellings: as written, and as config-weave prints it once evaluated. Run lines name variables, never their values.

A playbook run pushes config-weave and the playbook folder into one **guest directory**: the block's `guest_dir`, else the machine's profile's `playbook_dir` (§5.3), else `/var/lib/vmlab/weave` on Linux and `C:\weave` on Windows. The Linux default sits under `/var` because that is writable on read-only-root guests (image-based and verity-rooted systems, NixOS) and persists across reboots; vmlab creates the directory before pushing. The binary lands at `<dir>/config-weave` (`config-weave.exe` on Windows) and each playbook at `<dir>/playbooks/<flattened path>`. vmlab re-pushes the binary when the one last pushed to that machine had a different SHA-256 **or went to a different path**, or when `<binary> version` fails in the guest (a snapshot restore rolled it away). A block naming **`guest_bin`** — the absolute path of a config-weave already in the guest, as an image that converges its own `/etc` ships one — pushes no binary: vmlab probes `<guest_bin> version` and fails naming the path when it is missing or does not answer, and the playbook folder is still pushed to the guest directory. Such a block needs no host-side config-weave binary and is not subject to the x86_64 limit.

`vmlab validate` (and implicitly every other verb) evaluates the lab file against the vmlab WCL schema and fails before any side effect on errors including: unknown attributes, missing templates, undeclared segment references, static IPs outside their segment's subnet, duplicate static IPs/MACs, a `depends_on` or `depends_on_provision` entry naming an undeclared machine or the machine itself, cycles within either key (the two are separate graphs: a loop that crosses them cannot deadlock, because starting a machine never waits for provisioning, and is allowed), missing script files, archless or malformed template references, `scratch` VMs missing `arch`/`profile`/`disk`, `secure_boot = true` on a VM whose firmware resolves to SeaBIOS (§5.2 — either value may have been inherited, so the message names the layer each came from), a `secure_boot_keys`/`secure_boot_vars` key store where secure boot is off (named the same way), both of those set on one block, or a `secure_boot_vars` file that does not exist, playbook variable names that are not WCL identifiers or are set twice on one block, a playbook `guest_dir` or `guest_bin` that is not absolute for the machine's guest family (a drive-letter path on Windows, `/…` on Linux and macOS, either where the family is unknown), a Windows `guest_bin` not ending in `.exe`, a playbook on a macOS guest naming no `guest_bin` (§5.3), and Jarrah compilation errors in all referenced scripts. The goal mirrors Config Weave: validation catches everything that can be caught without touching QEMU.

Network validation (§9) requires a segment CIDR with zero host bits when
`subnet` is set. Route gateways must be unicast hosts on the declared subnet.
Validation skips gateway placement for automatically allocated subnets.
DNS servers must be unicast hosts and can be reached through routing or NAT.
Redirect targets must be unicast hosts and can be off-segment. A peer needs
a valid host and optional port (1–65535). Lab and segment DNS records need
valid names with an optional leading `*.`, and sinkhole patterns must be
nonblank. A forward targets a machine with a NIC on its segment. The name
`nat` is reserved whenever a NIC uses `nat = true`.

Dev machines (§19) add four rules, all cross-block — the ones WCL's own
decorator and schema validation structurally cannot see:

- More than one `@dev(default = true)` in a lab, naming both machines (§19.1).
- A blank `login.user`, a control character in it, or a hyphen as its first non-whitespace character (§19.2).
- `login { user = … }` with no `password` on a **Windows-family** profile (§19.2).
- `elevated` on a **Linux-family** or **macOS-family** profile (§19.2, §5.3).
- More than one `login` with `default = true` on a machine, naming both (§19.2).

### 5.2 VM hardware surface

A VM may set `balloon = true` (default off) for virtio free page reporting
and live memory targets. Reject it by name without KVM or with VFIO
passthrough. The VM starts with full boot RAM. Optional `memory_min`
requires the balloon and bounds targets from below (default 1 MiB,
positive whole MiB up to boot RAM). `vmlab vm balloon <vm> <size>` asks
a running VM to keep that much RAM, in whole MiB (bare or `MiB`) or
whole `GiB`, up to boot RAM. The target lasts for this run.
`status --verbose` and JSON machine status report the target, actual
guest RAM, cumulative released bytes and latest virtio statistics.

On a KVM machine configured with a virtio-balloon, the vmlab-hv control
socket accepts `set_balloon_target` in MiB of RAM to keep. The guest
adjusts asynchronously. `balloon_stats` reads the current size and last
driver sample. `balloon_changed` reports changes in guest RAM in bytes.
Machines without a balloon reject both commands as `unsupported`.

`ksm = true` on a `vm` or `container` opts that machine into Linux Kernel
Samepage Merging. The default is off. At launch vmlab-hv applies
`MADV_MERGEABLE` to each anonymous guest RAM region, including on emulated
machines. The daemon warns by machine name and skips merging for VFIO and
shared memfd RAM (pc, Apple M1 and x86 machines with virtio-fs shares).
Host KSM scanning is administered separately. Merging can reveal another
VM's pages and aid Rowhammer attacks. Labs with untrusted samples must
keep it off.

Each VM block can express:

- `cpus`, `memory`, `template`, `profile`. Explicit CPU counts and RAM sizes
  must be positive, including in template and variant definitions. A template's
  declared `disk` size must also be positive. Validation reports hardware
  resolution errors when the template and profile are locally available.
  Stored and imported template metadata, including variants, may specify
  1 to 255 CPUs and positive RAM up to 1 TiB. Machine-specific limits still apply.
- Additional disks (size, optionally pre-formatted from a folder — see §6.3)
- CD-ROM and floppy attachments (paths or `media {}` blocks built from folders)
- `share {}` blocks — host↔guest shared folders (§7.5): host path, guest mount path, optional `readonly = true`
- Multiple `nic {}` blocks — segment, optional static IP, optional fixed MAC (generated and persisted otherwise), optional `isolated = true` for port isolation (§9.1). **A VM with no `nic {}` blocks gets no network hardware at all** — air-gapped is the default, connectivity is always explicit. `nic { nat = true }` is the shorthand for internet-only access (§9.7).
- `nested = true` — enables nested virtualisation: the guest CPU carries VMX/SVM. Under KVM on x86 a VM without it has both masked (`-cpu host,vmx=off,svm=off`), so the switch — not the host — decides what the guest sees; with it the host CPU passes through whole. `up` warns, naming the fix, when the host's `kvm_intel`/`kvm_amd` module has its own `nested` parameter off. TCG and non-x86 guests are unaffected. On an Intel host a nested guest with `hyperv` on also gets the invariant TSC, without `tsc = "host"`, when the host CPU has one and KVM reports the host TSC as stable (`invariant_tsc` and `stable_tsc` of `vmlab-hv --probe`): the Windows hypervisor otherwise exits for each clock read of Windows. A host CPU that has it on a host whose TSC is not stable gives one line in the log of vmlab-hv, and the guest runs without it
- `cpu_model = "pentium3"` — the QEMU `-cpu` model the guest sees, for guests the host CPU's CPUID breaks (Windows 95/98 Setup on a modern host). Set on a profile, a template or the VM and inherited like the hardware below; when one resolves it replaces the accelerator default (`host` under KVM, `max` under TCG) under either accelerator. Any non-empty name is accepted — QEMU owns the catalogue and refuses one it does not know at start. Exclusive with `nested = true`: the named model decides the CPU features, so validation refuses the pair, naming the layer the model came from
- `hyperv = true` — Hyper-V enlightenments for a Windows guest. Under KVM the `-cpu` string gains `hv-relaxed,hv-vapic,hv-spinlocks=0x1fff,hv-vpindex,hv-runtime,hv-time,hv-synic,hv-stimer,hv-frequencies,hv-reset,hv-tlbflush,hv-ipi`, so Windows reads its clock from the Hyper-V reference TSC page instead of an emulated timer (about 5.7 µs a read on native KVM and 51 µs nested under WSL2, against about 20 ns) and takes fewer exits for interrupts, timers, TLB flushes and IPIs. Set on a profile, a template or the VM and inherited like the hardware below; the shipped `windows-11`, `windows-10`, `windows-server` and `windows-legacy` profiles set it, `windows-xp` and `windows-9x` do not, and `hyperv = false` on a VM turns it off. It applies under KVM only and never with a `cpu_model`: under TCG or a named model it is not applied, and `up` says so when the VM itself set it. Where the host's KVM virtualises the APIC (`kvm_intel` `enable_apicv` or `kvm_amd` `avic` on), the string also gains `hv-avic` and the argv `-global kvm-pit.lost_tick_policy=discard`: SynIC's AutoEOI otherwise turns APICv/AVIC off for the VM, and PIT tick re-injection turns AVIC off, so every end-of-interrupt is an exit — about a third of an idle Windows 11 24H2 or Server 2025 guest's exits, since that guest takes 512 clock interrupts a second on every vCPU. Without APICv/AVIC neither is added, because giving up AutoEOI there costs an exit per interrupt. `+invtsc` is deliberately not among the flags: it makes QEMU refuse migration, and with it online snapshots (§7.3). vmlab-hv has no such limit and shows a nested guest on Intel the invariant TSC (`nested` above). Template build VMs resolve it like any VM, so builds get it too
- `apple_smc = true` — the Apple SMC a macOS guest reads its OSK from and refuses to boot without: an `isa-applesmc` device whose `osk` is `host.apple.smc_osk`, given to QEMU in a mode-0600 `-readconfig` file that is removed once QEMU is up and never in its argv, and `-smbios type=2`, the baseboard table macOS looks for and QEMU emits only when asked. The host must supply the key from its owner's Apple hardware. Set on a profile, a template or the VM and inherited like the hardware below; off when no layer says, and set by the shipped `macos` profile only
- `input = "ps2" | "usb"` — the keyboard and pointer. `ps2` (the default) is the machine's PS/2 keyboard and a `usb-tablet` on `-usb`'s controller. `usb` is for a guest that reads no PS/2 keyboard (macOS, and OpenCore before it): on `q35`/`pc` a `qemu-xhci` with the id `xhci` carries a `usb-kbd` and a `usb-tablet`, and `-usb` is not added; on `virt` the `usb-kbd` joins the tablet on the xHCI it already has. Neither device is bound to the display: QMP `send-key` names no console, and QEMU hands console-less input to the newest unbound keyboard — the USB one, created after the PS/2 one — so scripted keys reach the keyboard the guest reads, and `input_transport = "qmp"` works on such a guest. Set on a profile, a template or the VM and inherited like the hardware below
- `tsc = "host"` — an invariant TSC pinned at the host's frequency. Under QEMU with KVM the `-cpu` string gains `,+invtsc,tsc-frequency=<Hz>`. macOS needs it, because QEMU fills the VMware CPUID leaf XNU reads its TSC frequency from only for a known, stable TSC. A bare `+invtsc` makes QEMU refuse migration, and with it online snapshots (§7.3); an explicit frequency lifts that, so the two only ever go together. The frequency is read from KVM at the VM's **first** KVM start and pinned in `.vmlab/vms/<vm>/tsc-hz`; every later start reuses the pin. QEMU probes through a paused emulator with no devices, using the VM's QEMU binary and its vCPU's QMP `tsc-frequency` property. With `hypervisor = "vmlab"`, `vmlab-hv --probe` reads KVM through an unstarted scratch vCPU and reports the frequency and invariant/stable flags; an unavailable, non-invariant or unstable TSC refuses the first pin. A VM that already has a pin probes its host at every later start too, because the TSC can become unstable and a lab can move to another host: when the host no longer offers a stable invariant TSC, or the probe fails, the start prints one warning with the reason and what to do, the VM starts, and the pin stays. The TSC is stable when KVM uses it as the clock of a VM (`KVM_CLOCK_TSC_STABLE` of `KVM_GET_CLOCK`), which needs the TSC or the Hyper-V TSC page as the clock source of the host. The machine description carries `invtsc = true` and `tsc_khz`, applied to every vCPU. Both hypervisors record the guest frequency in online snapshots and refuse a restore at a different guest frequency. A different host must support the original pin; KVM runs a pin within its tolerance of the host's without scaling and otherwise requires scaling support. On a host without it a pin below the host's frequency fails the start, and a pin above it starts with a warning in the log of vmlab-hv, because the guest TSC then runs slow and jumps forward. Reading the frequency afresh would break restores after the host kernel recalibrates its TSC at a reboot. Under TCG it is not applied, and `up` says so, inherited or not, because a guest that asked for it usually does not boot without it. Set on a profile, a template or the VM and inherited like the hardware below; unset is the hypervisor's default TSC

  `apple_smc` and `tsc` are x86 only: a VM of another arch that resolves either is refused, naming the layer it came from. Both, with `input`, are recorded in a template's metadata and its OCI config blob (§6.4) beside `cpu_model` and `hyperv`, and a variant may override each (§6.6)
- `accel = "tcg"` — the accelerator, `kvm` or `tcg`, for guests KVM cannot run reliably (Windows 95 on an AMD host hangs on the Win9x TLB-invalidation bug, whose only KVM workaround — `kvm_amd npt=0` — is host-wide; TCG emulates the TLB). Set on a profile, a template or the VM and inherited like the hardware below. Unset, vmlab picks KVM when it is usable and falls back to TCG with a warning; `tcg` always emulates, even where KVM works, with no warning, and `-cpu` stays `max` unless `cpu_model` names one; `kvm` refuses to start the VM, naming the setting, when KVM is unusable rather than falling back. `tcg` is exclusive with `nested = true`, which needs KVM, so validation refuses the pair, naming the layer the `tcg` came from
- `gpu {}` — GPU acceleration, with a `mode` selecting between:
  - `passthrough` — full VFIO passthrough of a host GPU (below). Exclusive: the device leaves the host for the VM's lifetime.
  - `virgl` — paravirtualised OpenGL (virtio-gpu-gl + virglrenderer): the guest's GL is rendered on the host GPU, which stays shared — multiple VMs can accelerate at once. Requires guest virtio-gpu drivers (mature on Linux; Windows guest 3D support for virtio-gpu is limited and should be documented honestly rather than promised).
  - `vulkan` — paravirtualised Vulkan via virtio-gpu Venus. Newer and less settled than virgl; offered with the same guest-support caveats.
  - `agx` — the Apple M1's own GPU, vmlab-hv's model of the AGX, on a `board = "j274"` machine only (§22.9). The guest's driver is Asahi's, unchanged, and the model renders its jobs through the host GPU's Vulkan.

  **Shared-memory monitor.** `virtual_display = true` inside a passthrough `gpu {}` enables the version-one virtual monitor for Windows on `hypervisor = "vmlab"`. Default false. It requires the Windows indirect display driver and the virtio-win IVSHMEM driver in the guest. Native viewing, VNC, recording, and vision commands use its frames after the first publication, with the emulated display retained for boot and fallback. A blanked or absent driver, or a heartbeat that stops advancing for three seconds, returns output to the emulated display. Viewer resize hints become preferred guest modes, clamped to 3840x2160. QEMU, virgl, and vulkan refuse this option. `virtual_display_memory` defaults to `128MiB` and requires `virtual_display = true`. It must be a power of two sufficient for three 3840x2160 XRGB8888 buffers plus the 4KiB header and 256x256 cursor area, so 128MiB is the minimum accepted size. These settings apply at VM start and are the lab's choice, never inherited from a sealed template.

  The Windows indirect display service activates the monitor as the signed-in console user on the default desktop. Installation without a console user defers activation until sign-in. Windows can reuse the saved display configuration at subsequent sign-ins.

  **Window device.** `window_device = true` on a VM gives it the window device of the apps console (`hv/docs/plans/apps-console/`): a second shared-memory PCI device of the same model, version 2 of its layout, with 32 window slots, which a helper in a Windows guest publishes each app window into and vmlab-hv serves as a surface of its own. The device is on by default since AC11 for x86_64 VMs with the `windows-11` or `windows-server` profile on q35 with OVMF and Secure Boot off. Elsewhere the default is off. The setting is never inherited, and `window_device = false` disables it. Windows app sharing uses the apps console, and AC12 removed RDP RemoteApp (§20.1). `window_device_memory` (default `256MiB`, a power of two of at least `64MiB`) needs the device. It is vmlab-hv's, Windows's and q35's only, allowed with every `gpu {}` mode and with none, and beside `virtual_display`. **It needs Secure Boot off**: the guest's IVSHMEM driver does not load under Secure Boot, and vmlab ships no signed driver. `secure_boot = true`, from any layer, is refused, and so is a start on a variable store that was booted with Secure Boot on, which vmlab does not replace. Adding or removing it changes the machine an online snapshot restores against.

  The paravirtualised modes must coexist with vmlab's headless VNC model — host-side rendering with the framebuffer scraped for VNC/screenshots (QEMU's egl-headless-style display path). **⚠ Implementation note:** exact device/display flag combinations for virgl/Venus alongside VNC, and their behaviour on WSL2's GPU stack, change across QEMU versions and must be verified at implementation time rather than taken from this document. Screenshot/image-matching APIs (§10.3) must keep working in all GPU modes.

  **One display adapter.** A paravirtual GPU is the guest's only display adapter: on x86 (`q35`, `pc`) vmlab emits the VGA-compatible `virtio-vga-gl`, which keeps firmware and the boot console on the device and stops the machine adding its default std VGA; on machines without legacy VGA (`virt`) it emits `virtio-gpu-gl` with `-vga none`. A second adapter in the guest leaves Venus enumerating no device. `vulkan` adds `venus=true,blob=true,hostmem=<vram>`, defaulting to `4G`; QEMU refuses Venus without blob resources. The display is `egl-headless`.

  `gpu.vram: std.ByteSize?` selects the host-visible shared-memory window per VM, default `4GiB`. Both hypervisors accept powers of two from `256MiB` through `256GiB`; validation refuses other sizes and any `vram` under `passthrough`. On QEMU it sets `hostmem=`; an explicit value on `virgl` also enables blob resources. On vmlab-hv it sizes the 64-bit BAR, shared-memory capability, and blob mapping bounds, with a PCI window above RAM large enough for alignment and the other BARs. KVM slots are consumed per mapped blob, not per aperture page. A guest address width too small for RAM and that window is refused. The setting takes effect on the next start, does not reserve physical host VRAM, and does not change the host Vulkan heap sizes Linux Venus reports. The current guest/win3d driver reads the capability length but clamps its blob allocator to 16 GiB. Accelerated-GPU online snapshots on vmlab-hv remain refused; the selected size is part of the machine-description digest checked at restore.

  On vmlab-hv, if the guest places a VFIO BAR or the virtio-vga blob window
  over guest RAM, RAM stays mapped and the VM keeps running. Direct mappings
  for that BAR resume when the guest moves it to a valid address.

  An omitted `vram` preserves QEMU's existing virgl device without blob resources; an explicit value enables its host-visible window. The current guest/win3d KMD describes that window as a WDDM aperture segment. Its size does not directly set DXGI dedicated video memory or Windows's shared-system-memory budget. Reporting dedicated video memory requires a driver memory-segment implementation, including its backing and paging operations, rather than a larger BAR alone.

  The win3d resolution helper runs with the console user's primary token and environment. It does not request a linked administrator token.

  The win3d KMD waits up to 250 ms for the no-op following each hardware pointer upload. A late completion cannot end another upload's wait.

  The win3d KMD requires administrator access for timeout diagnostics, flip trace reads and trace controls. The installer package accepts only a non-trace KMD whose SHA-256 matches its build record. A thread waiting in the KMD for the host can end: the busy-resource escape waits alertable, and a control request gives up after 60 seconds. A DMA buffer that cannot be allocated or queued fails through the timeout and reset, without a bugcheck.

  The Linux KMD build runs Clang static analysis on each patched driver and VirtioLib source before compilation. It logs findings as warnings and stops if the analyzer exits unsuccessfully.

  **Host GPUs.** Which GPU is a fact about one machine, and a lab file travels between machines, so a lab never carries a PCI address. The user's host config declares each host GPU by name, beside `host {}`:

  ```wcl
  gpu "AMD1"    { address = "0000:72:00.0" }
  gpu "Nvidia1" {
    address     = "0000:01:00.0"
    default     = true
    qemu_binary = "/opt/qemu-vmlab/bin/qemu-system-x86_64"
    qemu_env    = { VKR_DEBUG: "validate" }
  }
  gpu "Nvidia2" { address = "0000:05:00.0"  vulkan_icd = "/usr/share/vulkan/icd.d/nvidia_icd.json" }
  ```

  At host config load, `address` and each `passthrough_functions` entry must be full hexadecimal PCI addresses in `dddd:bb:dd.f` form, with device `00` through `1f` and function `0` through `7`. Letters are normalized to lowercase for sysfs.

  The label is the name, matched case-insensitively everywhere, so two labels differing only in case are an error. `address` (the host PCI address) is required; `vulkan_icd`, `qemu_binary`, `qemu_env`, `keepawake`, `hide_uncached_memory` and `passthrough_functions` are optional. At most one block carries `default = true`; when exactly one block is declared it is the default without it. A lab's `gpu {}` names one with `host_gpu = "AMD1"`, or names none and takes the default. The lab daemon picks at VM start:

  - `host_gpu` declared on this host — that GPU.
  - `host_gpu` not declared on this host — `virgl` and `vulkan` warn once (``host GPU `X` is not declared on this host; using the default `Y` ``) and take the default; `passthrough` refuses, naming the host's declared GPUs, because handing the guest a different card takes that card away from the host.
  - `host_gpu` unset — the default.
  - Nothing resolves (none declared, or the name missing with no default) — `virgl` and `vulkan` render where QEMU puts them, with no render node and no loader filter but the inherited loader variables still stripped, and `up` warns once when the host has more than one render node, naming each with its PCI address and driver and pointing at declaring a `gpu "<name>" {}`; `passthrough` refuses: ``passthrough needs a host GPU: declare `gpu "<name>" { address = ... }` ``.

  The picked GPU's address is resolved through sysfs. Under `passthrough` it must name a PCI device and becomes `vfio-pci,host=<address>`. On vmlab-hv the card's other PCI functions go with it (below, `passthrough_functions`). Under `virgl` and `vulkan` `/sys/bus/pci/devices/<address>/drm/renderD*` is the render node, which becomes `egl-headless,rendernode=<node>` so the VNC scanout comes from the GPU that renders (a mismatch shows a black console); the device's `driver` link names the kernel driver. A device with no render node is refused there, lazily, naming the GPU. `vmlab status -v` names the host GPU a VM's start picked (`host_gpu=AMD1`).

  v0.24's lab `gpu.address`, lab `gpu.vulkan_icd` and host `gpu_address` are gone; a file still carrying one fails with a message saying where it went.

  **Vulkan loader filter.** `virglrenderer` hands Venus every physical device the Vulkan loader returns, so under `vulkan` the lab daemon filters the loader in the emulator's own environment when it spawns it — never by inheritance from the supervisor. Every emulator starts with `VK_DRIVER_FILES`, `VK_ICD_FILENAMES`, `VK_LOADER_DRIVERS_SELECT` and `MESA_VK_DEVICE_SELECT` removed (with the PCI filter's own variables, below); then, for a picked GPU, `VK_LOADER_DRIVERS_SELECT` is set from its driver (`amdgpu` → `*radeon*`, `i915`/`xe` → `*intel*`, `nvidia` → `*nvidia*`). The host GPU's `vulkan_icd`, a path to an ICD JSON, overrides that with `VK_DRIVER_FILES=<path>`. `MESA_VK_DEVICE_SELECT` is never set: Mesa's device-select layer breaks Venus. Every emulator's `qemu.log` opens each run with its full argv and the variables vmlab set.

  **A host GPU's own QEMU.** A GPU's driver can need a QEMU the host's package does not provide: QEMU 11.1's `egl-headless` binds a blob scanout's LINEAR dma-buf as `GL_TEXTURE_2D`, which NVIDIA's EGL accepts only as `GL_TEXTURE_EXTERNAL_OES`, so a Venus guest on an NVIDIA card renders behind a black console until QEMU is patched; AMD and Intel accept the 2D binding and keep the stock QEMU. The need follows the GPU, not the lab, so it lives on the host GPU:
  - `qemu_binary` — an absolute path. Every VM whose `gpu {}` resolves to that host GPU, in all three modes, runs it instead of `qemu-system-<arch>` from `PATH`. A file named `qemu-system-<a>` whose `<a>` is not the VM's QEMU arch is refused, naming both; a file of any other name is taken as given. A missing or non-executable path is refused, naming the host GPU and the path, by `vmlab validate` for the GPUs a lab uses and again at VM start. Such a VM also gets `-L <dir>`, where `<dir>` is the stock QEMU's data directory — `<prefix>/share/qemu` for the `qemu-system-<arch>` on `PATH`, symlinks followed — when that directory exists, so a minimal build finds the firmware and option ROMs it was not installed beside; QEMU still searches its own data directory after `-L`, so a full build loses nothing. With no stock QEMU on `PATH`, nothing is added. `vmlab status -v` shows `qemu=<path>` after `host_gpu=` for a VM that ran one.
- `qemu_env` — a record of strings, `{ KEY: "value" }` (WCL has no map type; the keys are identifiers). Applied to the QEMU process's own environment after the inherited Vulkan loader variables are removed and vmlab's derived `VK_LOADER_DRIVERS_SELECT`/`VK_DRIVER_FILES` and PCI-filter variables set, and an explicit host setting beats a derived one: a `qemu_env` key replaces vmlab's value for it. A key that is empty or contains `=` is refused. The `vmlab: env:` line lists every variable vmlab set, `qemu_env` included, with values. `vmlab status -v` shows the same set after `qemu=`, as `env=NAME=value,...` by name, values in full (the host user controls this configuration and a path is the usual value; do not put secrets here because logs and status expose these values, and untrusted guests and templates must not supply host configuration); `vmlab status --json` carries it as the VM's `qemu_env` object. Both are what the VM was started with, recorded at that start, so a host config edited since does not change what a running VM reports; a VM that set nothing shows no `env=` and no `qemu_env`.

  There is no host-wide `qemu_binary` and no one-off CLI override. A template build runs on vmlab-hv as well. A template's `gpu {}` (§6.1) picks the host GPU of its build VM by the same rules, and a clone does not inherit it.

  **One device per guest: the PCI filter.** Two identical cards (two RTX 5090s) both match the driver filter (`*nvidia*`), and the Vulkan loader cannot filter by PCI address; Mesa's device-select layer could, but breaks Venus. So under `vulkan`, for a picked GPU, the emulator also gets vmlab's own implicit Vulkan layer, `VK_LAYER_VMLAB_pci_filter`: it answers `vkEnumeratePhysicalDevices` and `vkEnumeratePhysicalDeviceGroups` with only the device whose `VK_EXT_pci_bus_info` address is the host GPU's `address`, and passes every other call through. A Venus guest therefore sees exactly the card `egl-headless` scans out from — one device, on every host, identical cards or not; the layer is always on rather than only where two cards collide, because it costs one property query per device at enumeration and the guest then sees the same thing everywhere. A device that cannot report its PCI address is hidden, since it is not the one asked for.
  - The layer is C (`src/qemu/vk_pci_filter.c`) compiled by the crate's build script and embedded in the `vmlab` binary — no separate release artefact. At VM start the lab daemon writes it and its manifest into `<data dir>/vk-layer/<digest>/` (content-addressed, so a written directory never changes), and sets `VK_ADD_IMPLICIT_LAYER_PATH=<that dir>` and `VMLAB_VK_PCI_ADDRESS=<address>` beside the driver filter. The data directory, not the runtime one, because the loader maps the library executable and the runtime directory's `/tmp` fallback can be `noexec`.
  - `VK_ADD_IMPLICIT_LAYER_PATH`, `VMLAB_VK_PCI_ADDRESS` and `VMLAB_VK_PCI_FILTER_DISABLE` join the variables every emulator starts with removed. `qemu_env` still wins: `VMLAB_VK_PCI_FILTER_DISABLE = "1"` (the manifest's `disable_environment`) turns the layer off, and the guest again sees every card the driver filter matches.
  - The first enumeration in each renderer process says what the filter decided in `qemu.log`: `vmlab-pci-filter: 0000:01:00.0: kept NVIDIA GeForce RTX 5090, hid 1`. A Vulkan loader too old to honour `VK_ADD_IMPLICIT_LAYER_PATH` ignores it — no such line appears, and the guest sees every card the driver filter matches.
  - **The card's other functions: `passthrough_functions`.** A graphics card is more than one PCI function: its HDMI/DP audio is function 1 of the same slot. On vmlab-hv a `passthrough` guest gets them as one multi-function device: the card at function 0 of its guest slot, and each other function at the same guest slot under the function number it has on the host. With the key left out, every other function of the slot that is bound to `vfio-pci` goes, and one bound to another driver (or to none) stays with the host without an error or a warning. `passthrough_functions = ["0000:05:00.1"]` on the host GPU block is exactly what goes instead: each entry must be another function of the same slot and bound to `vfio-pci`, and one that is not is refused by name (``host GPU `Nvidia2`: `passthrough_functions` names 0000:05:00.1, which is bound to the host driver `snd_hda_intel`, not `vfio-pci` — vmlab never changes a driver binding``), by `vmlab validate` and at VM start. `passthrough_functions = []` sends the card alone. The GPU's `address` must be function 0 for any other function to go. A function the kernel cannot reset by itself (the usual audio function) is assigned without a reset. On QEMU the guest is handed the one `address`, and a non-empty list warns that it is ignored.

  - **Memory that is not coherent: `hide_uncached_memory`.** The host GPU setting defaults to `"auto"`, which enables the rule for the `nvidia` kernel driver. Explicit booleans override the driver decision. On some hosts (seen on an Intel CPU with an NVIDIA laptop GPU) a guest's CPU write to an uncached host-visible memory type does not reach the GPU, and the GPU's write does not reach the guest; images then arrive with 64-byte holes. When enabled the lab daemon sets `VMLAB_VK_HIDE_UNCACHED=1` beside the layer's other variables, and the same layer edits the answers of `vkGetPhysicalDeviceMemoryProperties`, `…2` and `…2KHR`: a memory type that is host-visible and coherent but neither cached nor device-local is reported without those two flags when another type of the same heap has every flag of it and is cached too. The type keeps its index and heap. A type with no such counterpart stays, so no heap loses its only mapping. Every guest driver then maps the cached type. The rule goes only where the layer goes (a `vulkan` guest with a picked GPU, on QEMU and on vmlab-hv), `VMLAB_VK_HIDE_UNCACHED` joins the variables every emulator starts with removed, and `qemu_env` still wins. The first memory query in each renderer process says what was hidden: `vmlab-hide-uncached: memory type 2 (uncached) is hidden, guests use type 3 (cached)`, or that nothing was. The host launch log records the policy decision and reason.

  **Runtime power management.** A GPU whose driver runtime-suspends it while idle (`power/control = auto`) is powered down between one lab's `down` and the next `up`, and on NVIDIA the resume boots the GSP firmware again; a failed resume (`Xid 119`, then `Xid 79`) loses the GPU until the host reboots, and QEMU aborts on it some 40 s after the VM was reported up. vmlab cannot change the power setting without root, so it does three things (ADR-0018):
  - A picked `virgl`/`vulkan` GPU whose `power/runtime_status` is `error` is refused at resolution, by validation and at VM start: ``host GPU `Nvidia1`: gpu address 0000:01:00.0: the device is in a failed power state (power/runtime_status=error) — its driver lost it on a resume, and it needs a reboot before a VM can render on it``.
  - `up` warns once per NVIDIA GPU a `virgl`/`vulkan` VM renders on that can runtime-suspend — `power/control` is `auto` and the driver's `/proc/driver/nvidia/gpus/<address>/power` does not report `Runtime D3 status: Disabled` (NVIDIA leaves `control` at `auto` on desktop cards whose runtime D3 it has disabled). The warning names the root fixes: a udev rule setting `power/control` to `on`, or `options nvidia NVreg_DynamicPowerManagement=0x00`. Only NVIDIA, because its resume is the failure seen and `auto` is the kernel default on other drivers.
  - `keepawake = "auto" | "on" | "off"` on the host GPU (default `auto`: the warning's condition) has the lab daemon ask the supervisor (`gpu.keepawake`), before the emulator spawns, to hold the GPU awake. The supervisor runs one helper per GPU, `vmlab-gpu-keepawake` (C, compiled by the build script, embedded, written to `<data dir>/gpu-keepawake/<digest>/`): an OpenGL ES context on the GPU through EGL's device platform that clears a 16x16 renderbuffer every 100 ms, because a context with no work does not keep an NVIDIA GPU from suspending. It runs until the supervisor stops, and exits by itself once the supervisor is no longer its parent. A helper that cannot start is a warning in the lab log, not a refused start. `vmlab status -v` shows `keepawake=on|off|lost|failed` after `host_gpu=` (`lost`: the helper exited since that start); `--json` carries it as `keepawake`. Template builds do not ask for one.

  Validation (§5.1) runs the same pick and resolution a start runs: `host_gpu` must be a non-empty string; a `passthrough` name this host lacks, or nothing to pick, is an error; a `virgl`/`vulkan` name this host lacks is a warning, not an error; and the picked GPU's address must name a PCI device (with a render node and a runtime power state other than `error`, for `virgl`/`vulkan`), its `vulkan_icd` must exist, and its `qemu_binary` must be an executable file for the VM's arch.
- `display`, `firmware`, `tpm`, `secure_boot` — normally supplied by the profile, overridable per VM. `display` takes vmlab's names (`virtio-vga`, `virtio-gpu`, `qxl`, `std`, `vmware` for `vmware-svga`, the VMware SVGA II macOS drives with no driver of its own) or a QEMU device name as given. A template's `display` is narrower, because template metadata comes from any registry and the string becomes a `-device` value: one of those names or a QEMU display device by name with no properties (`VGA`, `cirrus-vga`, `qxl-vga`, `virtio-gpu-pci`, `vmware-svga`, `bochs-display`, `ramfb`, `ati-vga`); a `template {}` block declaring another string is refused, and so is a pulled or imported template that records one. `secure_boot = true` is enforced: by default the VM's UEFI variable store starts from a template with Microsoft's keys enrolled, and a host with no such template refuses the VM rather than boot one in setup mode, where nothing is verified. **Only an x86_64 guest's variable store is protected from its own OS**: vmlab-hv lets nothing but SMM write it. An aarch64 guest runs on a `virt` machine, vmlab-hv's or QEMU's, which has no secure world, so its store is flash the guest kernel can write: secure boot there verifies the boot chain, but code in the guest kernel can replace PK, KEK, db and dbx or turn secure boot off, and the change survives a reset. `up` says so in a warning for every such VM, under either key store; it is not refused. No other VM and nothing on the host is reachable this way.
- `secure_boot_keys` and `secure_boot_vars` — the **key store** secure boot starts from, for guests signed with keys that are not Microsoft's (image-based systems that sign their UKI with a key the user generated, and enroll it themselves). `secure_boot_keys = "microsoft"` is the default and today's behaviour. `secure_boot_keys = "setup"` pairs the secure-boot CODE with the **blank** VARS, so the firmware starts in setup mode and the guest enrolls its own keys on first boot (systemd-boot's auto-enroll); the VM's own VARS copy keeps what it enrolled, and every later boot enforces it. Setup mode is only ever this explicit opt-in — the refusal above stands without it. `secure_boot_vars = "<path>"` (relative to the lab file) names a **pre-enrolled** VARS file — PK, KEK and db already set, e.g. by `virt-fw-vars` — copied once at first start in place of the bundled template, so the guest enforces from its first boot; it boots under the secure-boot CODE and must be the size of that CODE's VARS template (a start refuses another size). `secure_boot_keys` resolves VM > template > profile like the rest of this list; `secure_boot_vars` is declared on a vm or template block. The two are exclusive on one block, and both need `secure_boot = true` under OVMF: validation rejects either where secure boot resolves off, naming the layer each side came from — except a key store inherited from below the layer that turned secure boot off, which that layer has made moot. A template built with either records it in its metadata (`secure_boot_keys = "setup"`, or `"vars"` with the file stored beside its disk as `OVMF_VARS.fd`, carried by export/import and in the OCI config blob), so its clones start from the same store unless the VM names its own; a variant may override `secure_boot_keys` but carries no file of its own. Like every VARS copy, an existing VM's store is never replaced: update existing keys through authenticated guest-side servicing, without deleting or replacing `OVMF_VARS.fd`. A firmware asset update never changes an existing store.
- **UEFI firmware ships with vmlab.** The guest asset set carries firmware under `firmware/<arch>/`, pinned by version and sha256. For x86_64, vmlab builds the 4 MiB OVMF CODE and secure-boot CODE from the same pinned edk2 revision and configuration as Debian, with the vmlab wordmark replacing TianoCore's logo. The default `OVMF_VARS_4M.ms.fd` is rebuilt from Debian's store with the pinned current Microsoft x64 dbx, retaining Debian's PK and the full 2011 and 2023 KEK/db sets. The unchanged original remains selectable as `OVMF_VARS_4M.ms.debian.fd` through `secure_boot_vars`; the blank template stays unchanged. `SECUREBOOT-BUILDINFO.json` records source URLs, hashes, inventory and licensing. The flash layout remains compatible with existing per-VM VARS. `BUILDINFO` records the source commit and build hashes. For aarch64, vmlab builds the 64 MiB AAVMF CODE and secure-boot CODE from the same pinned edk2 revision with Debian's `qemu-efi-aarch64` configuration and the same wordmark. The default `AAVMF_VARS.ms.fd` adds the pinned Microsoft AArch64 dbx to Debian's enrolled store and retains all existing entries. The bundle includes the original `AAVMF_VARS.ms.debian.fd`, the unchanged blank store and an AArch64 `SECUREBOOT-BUILDINFO.json`. For riscv64, vmlab builds the 32 MiB EDK2 `RISCV_VIRT` CODE and VARS from the same pinned edk2 revision with Debian's `qemu-efi-riscv64` configuration, the same wordmark and the UEFI shell, and ships Debian's OpenSBI 1.8.1 `fw_dynamic.bin`, which vmlab-hv starts before EDK2 (§22.7). QEMU and vmlab-hv SeaBIOS guests receive the vmlab splash through their firmware inputs. The editable logo is `guest/logo/wordmark.svg`. A host needs no OVMF package, and every host boots the same bytes. The lookup, for plain UEFI and secure boot alike: the host config's `firmware_dir` (laid out `<dir>/<arch>/` like the bundled set, and authoritative for an arch it has a directory for), then the bundled set in the guest asset directories' order, then the host's distro firmware. A secure-boot CODE build is only ever taken with its enrolled VARS, unless the machine asks for setup mode or names its own VARS file (`secure_boot_keys`/`secure_boot_vars` above). Each VM copies its VARS template once, at first start, and keeps that copy. Beside it, `OVMF_VARS.boot` records whether the store's last start had secure boot, because a store is writable by the guest while secure boot is off and an enrolled store cannot be told from a blank one by its size. A start with `secure_boot = true` on a store last booted without it is refused, naming the store: deleting `OVMF_VARS.fd` gives the next start a freshly enrolled one. A store with no record predates it and is accepted, unless it is byte for byte the blank template where enrolled keys were asked for. The record goes where the store goes: into an offline snapshot and a freeze. A VM whose store was created under a firmware of another flash layout keeps booting a build of that layout. Nothing host-specific about firmware enters a template's sealed metadata — it records `firmware`, `secure_boot` and `secure_boot_keys`, never a path.
- The bundled x86_64 OVMF uses zero boot-menu wait and selective controller connection without replacing persistent BootOrder. Its default excludes edk2 networking and uses reproducible iPXE; `firmware_network_stack = true` selects native HTTP/PXE instead. `firmware_debug = true` selects DEBUG CODE and records port 0x402 alongside the UART log on either hypervisor. Paired `firmware_width` and `firmware_height` request a transient boot GOP mode on QEMU or vmlab-hv, bounded to 320..8192 by 200..8192. vmlab-hv uses the read-only fw_cfg transport from protocol/binary revision 450de8c or later. These options are per VM and require x86_64 OVMF. Reproducible SeaBIOS has separate q35 and legacy builds and paints the splash on both hypervisors during POST with no added wait. FW7, ARM firmware branding and tuning, is deferred.
- Optional lab signing trust uses `guest/enroll-secureboot.py` to append caller-provided public certificates to a new Microsoft-enrolled x86_64 VARS copy. PK, KEK, dbx, existing db entries, other variables and the flash layout remain intact. Select it with `secure_boot_vars` on a new VM; existing stores are never replaced. No production vmlab signing certificate or private key is bundled. The default remains Microsoft-only.
- `usb = true` — boot with a hot-plug xHCI controller that host USB devices can be passed through to at runtime (§5.2.1). Set on the VM or the profile; a template has no say in it. Default off.
- `audio = true` — give the guest a sound card whose playback is a host audio node of its own (§11). `microphone = true` adds the host's default microphone as its capture stream and needs `audio`. Both are the VM's alone — neither template nor profile has a say — default off, and need `hypervisor = "vmlab"` (§22): on a QEMU VM either is a validation error.
- `qemu_args = [...]` — **escape hatch**: raw arguments appended verbatim to the QEMU command line, last so they win

Values not set on the VM inherit from the template's recorded hardware; values not set there come from the profile; the profile's defaults are the floor. Precedence: **VM block > template > profile** (no template layer for `scratch` VMs, §6.5).

#### 5.2.1 USB passthrough

A running VM can be handed a USB device plugged into the host, and given it back, without a restart. The device leaves the host while the VM holds it.

If polling a passed-through device fails, the VM can still collect transfer results the host already reaped.

USB passthrough supports isochronous IN and OUT. The controller can queue multiple service intervals per poll and reports their results in guest order.

**The controller is opt-in.** `usb = true` (VM block > profile; default false) boots the VM with a `qemu-xhci` controller carrying the fixed id `usbx`, and every passed-through device hot-plugs onto its bus, `usbx.0`. On `q35`/`pc` it sits beside the controllers `-usb` adds; on `virt`, which already has an xHCI for its tablet, that controller gains the id instead of a second being added. It is opt-in because it changes the VM's hardware: an online snapshot taken without it no longer restores, and on q35 QEMU places the `usb-tablet` on the new xHCI rather than where it was.

**The host listing.** vmlab reads `/sys/bus/usb/devices`: per device its vendor and product ids, manufacturer and product strings, serial, negotiated speed, bus and device number, port path (`<bus>-<port>[.<port>...]`) and interface classes. Root hubs and hubs (class 09) are hidden. Holders are not tracked by the supervisor: its `usb.list` asks every running lab daemon what its machines hold (`machine.usb_attached`, all machines when none is named) and lists each device with the `lab/vm` holding it. A lab that does not answer within a few seconds is left out, and its devices list as free.

The supervisor queries labs concurrently with a three-second timeout per lab. An attach waits up to five seconds for the supervisor before entering the lab's USB operation lock. Under that lock it scans the host and checks current local attachments. Detach, release before restore and unplug detection use the same lock.

**Selectors.** A device is named by `<vid>:<pid>`, `<vid>:<pid>@<serial>` or `port:<bus>-<port>[.<port>...]`. A selector matching nothing is refused; one matching several is refused with every candidate listed by its `port:` selector.

Embedded template first-boot scripts cannot call `usb_attach` or `usb_attach_force` successfully on any machine, even with `usb = true`. Both return an error naming the target before selector resolution. Use a lab provision or the CLI to attach host devices.

**Attach** (`machine.usb_attach`; `vmlab usb attach`; Jarrah `usb_attach`) refuses, in this order:

1. A container — USB passthrough is for VMs.
2. A VM that is not running (a suspended one is refused as for every other operation that would change it), or one booted without `usb = true`: *"set `usb = true` on <vm> and restart it"*.
3. A malformed selector, or one matching no device or several.
4. A device another machine holds, in this lab or any other, naming the holder as `lab/vm`.
5. A device with a HID boot keyboard or mouse interface (class 03, protocol 01 or 02) unless forced (`--force`, Jarrah `usb_attach_force`): the host is probably using it as input, and loses it while it is attached. A receiver carrying both is named a keyboard.
6. A device that carries a filesystem the host has mounted, unless forced (the same `--force` and `usb_attach_force`): the attach takes the disk from the host's storage driver at once, so the mount loses its disk and what the host has not written yet. The block devices are those sysfs lists below the USB device, with their partitions and the mappings stacked on them (dm-crypt, LVM), each looked up by `major:minor` in `/proc/self/mountinfo`. The refusal names every block device and mount point and says to unmount first.
7. A device node, `/dev/bus/usb/BBB/DDD`, the vmlab process cannot open read-write. A stock node is `root:root 0664`, so this is the usual first refusal. It names the node and two fixes, one line each: `sudo setfacl -m u:<user>:rw <node>` for now, and a udev rule (`SUBSYSTEM=="usb", ATTR{idVendor}=="…", ATTR{idProduct}=="…", TAG+="uaccess"`) for good.

Before hot-plug the lab takes a nonblocking exclusive file lock on the device node. This reserves the device across labs even when the supervisor misses a holder. In that case the refusal reports contention without naming the holder. The lock lasts until attach fails, detach succeeds or VM tracking is cleared on stop.

The attach sends `device_add` of `usb-host` on `usbx.0` with the id `usbhost-<port path>`. Before claiming interfaces, vmlab-hv checks `hostbus`, the full `hostport` path and `hostaddr` (device number) against `USBDEVFS_CONNINFO_EX` on the open descriptor. If the kernel cannot report the path or any field differs, the attach fails.

At open, vmlab-hv queries the active configuration even when the device advertises only one. At configuration zero it waits for the guest to select a configuration before claiming interfaces. If reclaiming the original configuration fails, vmlab-hv releases partial claims and attempts to reconnect all drivers displaced at open.

**Detach** (`machine.usb_detach`; `vmlab usb detach`; Jarrah `usb_detach`/`usb_detach_all`) resolves its selector against what the VM holds, not against the host — the device may already be gone — or takes every one with `--all`. It is QMP `device_del`, waiting for QEMU's `DEVICE_DELETED` naming the device. The tracking is dropped even when QEMU no longer knows the device, so a detach never leaves a phantom attachment.

**Tracking is runtime only.** The lab daemon tracks attachments per VM in memory; nothing is persisted. A VM stop releases everything it held, with no per-device event — `vm.stopped` says it. Each attach and detach emits `usb.attached` / `usb.detached` carrying `vm`, `port`, `id` (`vid:pid`), `product` and `qdev_id`; a detach vmlab made on its own adds `reason`: `unplugged` or `restore`.

**Return on detach and exit.** On `quit`, guest power-off or a handled termination signal, vmlab-hv detaches the remaining host devices before exit, even if a control connection still holds the VM open. Detach releases the claimed interfaces, attempts a device reset, restores the original nonzero configuration if changed and requests reconnection only for interfaces that had drivers. A reset cannot undo persistent writes, including firmware changes.

**Unplugged from the host.** QEMU keeps a `usb-host` device whose host device left: it detaches from the guest's bus, waits for a match to reappear, and emits no QMP event either way. So while any device is attached the lab daemon reads sysfs every 2 seconds, and an attachment whose port is empty, or holds a device with a different device number (a replug), is removed with `device_del` and reported as `usb.detached` with `reason = "unplugged"`. The watch stops once nothing is attached.

**Snapshots.** An online snapshot of a VM holding host devices is refused, naming them and saying to detach first (`vmlab usb detach <vm> --all`): a restore of one could only succeed with the same devices attached at the same ports. QEMU 11.1 itself saves one (`usb-host` migrates its state) and loads it while the device is still attached, but a load once it is detached fails — *"Unknown section or instance '…/usb-host' … Make sure that your current VM setup matches your saved VM setup, including any hotplugged devices"* — and vmlab cannot promise the device will be plugged in, at the same port, whenever the snapshot is restored, so it refuses at capture rather than produce a snapshot that may never restore. An offline snapshot is unaffected — a stopped VM holds nothing. An online restore detaches every device the VM holds first (`reason = "restore"`), since the guest it rewinds to never saw them; an offline restore stops the VM, which releases them anyway.

**Surfaces.** The CLI is `vmlab usb list [--json]`, `vmlab usb attach [lab/]vm <selector> [--force] [--json]` and `vmlab usb detach [lab/]vm (<selector> | --all) [--json]`. A script has `lab.usb_devices()` and, on the machine handle, `usb_attach`, `usb_attach_force`, `usb_detach`, `usb_detach_all` and `usb_attached` (§10.1, §10.3). The wire commands are the lab daemon's `machine.usb_attach`, `machine.usb_detach` and `machine.usb_attached`, and the supervisor's `usb.list`.

### 5.3 Guest OS profiles

Profiles bundle known-good hardware defaults. Starter set (final list and exact defaults to be confirmed against current QEMU/OVMF behaviour at implementation time):

| Profile | Machine | Firmware | TPM | Default devices |
|---|---|---|---|---|
| `windows-11` | q35 | OVMF secure-boot build in setup mode (`secure_boot_capable`), secure boot off | swtpm 2.0 | virtio disk/net (with driver media support during template build), QXL or virtio-gpu, virtio-serial agent channel |
| `windows-server` | q35 | OVMF | swtpm 2.0 | as above |
| `windows-legacy` | i440fx or q35 | SeaBIOS | none | IDE/SATA disk, e1000 NIC, std VGA — for Vista/7/2008-era guests with no virtio storage/net drivers at install time; virtio-serial agent channel (virtio-win covers this era) |
| `windows-xp` | i440fx | SeaBIOS | none | as `windows-legacy`, but `agent_transport = "isa-serial"`: NT4 through XP/2003 have no virtio drivers at all, so the legacy agent (§7.4) speaks over a 16550 on COM1; `rtc = "localtime"` (§7.3) |
| `windows-9x` | i440fx | SeaBIOS | none | IDE disk, PCnet NIC, Cirrus VGA, VNC input, `isa-serial` agent channel, `rtc = "localtime"` (§7.3), `pit_ticks = "discard"` — DOS, Windows 3.x through ME |
| `templeos` | i440fx | SeaBIOS | none | IDE disk, std VGA (it drives VBE directly), no network by design; `agent_transport = "isa-serial"` for the HolyC agent |
| `linux-modern` | q35 | OVMF | none | virtio everything |
| `linux-generic` | q35 | SeaBIOS | none | virtio disk/net, conservative elsewhere — older or unusual distros |
| `macos` | q35 | OVMF, no secure boot | none | Intel macOS through OpenCore: AHCI (`sata`) disk, virtio-net, VMware SVGA, USB keyboard and tablet, Apple SMC, pinned invariant TSC, virtio-serial agent channel (below) |
| `custom` | nothing assumed | — | — | user supplies everything via VM/template attributes and `qemu_args` |

No shipped profile turns secure boot on: the apps console's IVSHMEM window driver and the test-signed win3d driver load only with it off, and Windows 11 setup needs UEFI that can do secure boot and a TPM, not secure boot enforced. A profile's `secure_boot_capable = true` (set by `windows-11`) boots OVMF's secure-boot build on the blank variable store when secure boot is off: setup mode, no keys, `SecureBoot` = 0, verifying nothing. `secure_boot = true` on a VM or template turns it on. A machine that already exists keeps its UEFI variable store, so one made while `windows-11` turned secure boot on, still booting the secure-boot build on its enrolled store, keeps it on until it is made again.

Profiles are data, not code: shipped as WCL, user-overridable and user-extensible from a profiles directory in XDG config.

Besides hardware, a profile says how its guest behaves when stopped: `acpi_shutdown` (default `true`) is whether it shuts down on an ACPI power-button press, which the graceful stop ladder plans from (§7.2). Besides that, a profile may carry guest-OS-shaped defaults a lab would otherwise repeat: `workspace_guest` (§19.1) and `playbook_dir`, the guest directory a `playbook {}` block pushes into when it names no `guest_dir` (§5.1) — so a profile for a read-only-root image fixes it for every lab. It must be an absolute guest path.

A profile also says what the x86 timer (the PIT) does with ticks its guest was too late to take: `pit_ticks = "replay"` (the default, and KVM's) delivers each of them later, one straight after another, which keeps the clock of a guest that counts ticks; `"discard"` drops them. It is the profile's alone, a fact about the guest OS like `rtc`. `windows-9x` sets `discard`: Windows 9x Setup runs part of itself in standard mode, and its DOS extender halts with "Bad Fault in MS-DOS Extender" in the burst of timer interrupts a replay is. `windows-xp`, `windows-legacy` and `templeos` keep `replay`: NT keeps its time by counting ticks, and none of them is known to fail on a replay. A machine with Hyper-V AVIC discards them whatever the profile says. The key means nothing on a machine without a PIT (aarch64, riscv64, a container).

#### macOS guests

The `macos` profile boots Intel macOS (Tahoe and earlier) through OpenCore. **OpenCore is not vmlab's**: the template carries it in its disk's EFI system partition, and OVMF boots it like any UEFI application. The profile is the command line that boots it: `machine = "q35"`, `firmware = "ovmf"`, `secure_boot = false`, `tpm = false`, `disk_bus = "sata"` (macOS's own AHCI driver — OpenCore does not boot from AppleVirtIO's block personality), `nic_model = "virtio-net-pci"` (native from Big Sur on; it and the agent's virtio-serial port sit on `pcie.0`, where QEMU keeps them transitional, the only mode AppleVirtIO drives), `display = "vmware"` (there is no Apple virtio GPU driver on x86; the screen is OpenCore's GOP mode, 1280×800), `cpu_model = "Skylake-Client-v4,-hle,-rtm,kvm=on,vendor=GenuineIntel,vmware-cpuid-freq=on"` (a model macOS supports, the TSX flags it lacks off, and the VMware CPUID leaf XNU reads its TSC and bus frequencies from), `hyperv = false`, `apple_smc = true`, `input = "usb"`, `tsc = "host"` (§5.2), `cpus = 4`, `memory = 8GiB`, `workspace_guest = "/Users/Shared/src"`, and `acpi_shutdown = false`: macOS does not act on the ACPI power button, so its graceful stop is the agent's (§7.2). It leaves the `virtiofs` capability off.

The profile requires `host.apple.smc_osk` in host configuration before validation
or launch can succeed. Obtain the 64-character key from your own Apple hardware
by reading `OSK0` and `OSK1` with the public `smc_read` approach. vmlab contains
no copy of the key. The manual's host-config reference explains how to set it.
vmlab-hv runs macOS machines (§22, its macOS phase), and a new macOS VM
selects it like any other supported VM. It presents the profile's hardware as
QEMU does: VMware SVGA without a VGA BIOS, a USB keyboard, `Skylake-Client-v4`
with VMware's frequency leaf, the MSRs macOS touches answered from a fixed
table (`hv/docs/macos-msrs.md`; so the `ignore_msrs`
warning below is QEMU's only), the SMBIOS baseboard and an Apple SMC serving
the host's key. Its virtio-net is transitional and single-queue, so it takes
the plain stream socket and no TAP. The key reaches vmlab-hv through a
mode-600 pipe at the machine description's path, which is then replaced by
the redacted description: it is never on an argv or in a file.

**The family.** A profile may set `family = "windows"`, `"linux"` or `"macos"`. Otherwise the matching name prefix determines the family. With no match, validation skips family-specific rules and guest commands default to Linux. Containers always run Linux. A macOS family VM uses the macOS hardware rules on x86 even without an Apple SMC. The following rules apply to macOS guests.

- **Agent.** `vmlab-agent` built for `x86_64-apple-darwin` rides virtio-serial `vmlab.agent.0`, seen in the guest as `/dev/cu.vmlab.agent.0`, and runs as root under launchd (§7.4).
- **Boot identity** (§10.3) is `kern.bootsessionuuid`, read with `/usr/sbin/sysctl -n kern.bootsessionuuid`.
- **Shares** (§7.5) ride SMB: `mkdir -p <guest path>`, then `/sbin/mount_smbfs [-o rdonly] //<user>@<gateway>/<share> <guest path>`, with `/usr/bin/expect` answering the password prompt over a private terminal and no dialect named — the client negotiates SMB 2/3. The mount runs through `sudo -u` as the account at the screen, else the first account with a UID of 501 or more, because macOS serves an SMB mount only to its owner and to root; that account gets an empty mount point, and a mount point with another owner's files stays root's, as does its share. A share declared `transport = "virtiofs"` is reported unmountable (*"macOS guests have no virtiofs client — mount it over smb instead"*), not attempted; `auto` never chooses it.
- **Logins** (§19.2) follow Linux's rules: the agent is root, so a `login {}` needs no `password`, and `elevated` is a validation error.
- **Playbooks** need `guest_bin` (§5.1): config-weave ships no macOS binary for vmlab to push, so validation refuses a macOS `playbook {}` that names none. The guest directory defaults to `/var/lib/vmlab/weave`, as on Linux.
- **Shared apps** (§20) are refused by name: macOS serves none of the protocols vmlab carries.
- **Dev machines** (§19.1) land their workspace at `/Users/Shared/src`: `/` is the sealed system volume, and `/Users/Shared` is on the Data volume, where any login can make a directory.
- **`vmlab machine repair-agent`** (§19.4) stages `/Library/vmlab/vmlab-agent.new`, renames it over `/Library/vmlab/vmlab-agent` and restarts the job with `launchctl kickstart -k system/dev.vmlab.agent`, detached so it completes though the requester is what it kills.

**The host.** XNU reads Intel MSRs KVM does not emulate, and KVM injects a #GP for each unless the `kvm` module's `ignore_msrs` is on — on an AMD host that is every boot. So `up` warns for a macOS VM (its profile's family, or `apple_smc` resolved on) running on QEMU under KVM when `/sys/module/kvm/parameters/ignore_msrs` is not `Y`, naming the fix: `options kvm ignore_msrs=1 report_ignored_msrs=0` in a file under `/etc/modprobe.d`, and `echo 1 | sudo tee /sys/module/kvm/parameters/ignore_msrs` until the next boot. It is a warning, not a refusal; the guest then faults during boot. vmlab-hv needs no module parameter: for a macOS guest it answers the MSRs in `hv/docs/macos-msrs.md` itself, and every other unknown MSR still faults.

An online snapshot restores the set of MSR indices that vmlab-hv had logged at capture. An index first seen after capture can be logged again after restore. A guest reset keeps the current set.

---

## 6. Templates

### 6.1 Template definition and build

Local assets declared by a template or selected variant must use relative
paths without `..` and resolve within the template root. This covers source
images, `secure_boot_vars`, `m1n1`, `first_boot`, provision scripts, playbooks,
and disk and media folders. The build checks symbolic links inside those
folders too. Store files inherited from another template remain in the store.
Provision scripts still run as trusted host code.

The synthetic build lab keeps its playbook variables in memory on the host.
Its recovery file records only the lab name. Build lab events stream live
without an event history. Serial and hypervisor logs stay in the private
build work directory (mode `0700`). The supervisor removes it when the
build ends or reaps an abandoned build at startup.

During agent verification, x86 and x86_64 `linux-modern` templates must
pass `modprobe virtio_balloon` in the installed guest. Container guests
load the driver from the initramfs (§18). The Windows Server 2025 example
stages virtio-win's Balloon driver and verifies automatic startup of
`BalloonService` (`blnsvr.exe`). Windows needs a balloon target to return
memory because the driver lacks free page reporting. These build checks
require no attached balloon device.

Templates are defined in `template {}` blocks — in a dedicated WCL file or alongside a lab — and built with `vmlab template build`. A template block specifies:

- **Source** — one of:
  - `iso` — installer ISO, local path or URL + required hash (`sha256 = "..."`). A URL is `https://` only, and a redirect does not leave HTTPS. URL artefacts are downloaded to a cache and verified before use. The download and the expanded output of a `.gz` or `.xz` URL each have a 32 GiB limit. Before each step, vmlab reduces that limit as needed to leave 1 GiB free on the cache filesystem.
  - `qcow2` — existing disk image, local path or URL + hash. Imported as the base.
  - another template (`from = "<arch>/<name>@<version>[#<variant>]"`) — layered builds: take an existing template, run more provisioning, seal as a new template. The reference resolves as a build context (§6.6): no `#` seeds from the source's default variant (its base, when it has none), `#<variant>` from that variant, `#base` from the base. Seeding flattens the selected disk's chain into the working disk. The surface check and the first-boot script the build boot runs come from the *effective* metadata of what was selected; `#base` runs no first-boot script.
  - `scratch` (§6.5) — blank disk; the build's attached installer media and provision script do everything.
- **Hardware** — disk size, profile, and any §5.2 attributes; these are recorded into the template's metadata and become the inheritance layer for VMs.
- **Build GPU** — a `gpu { mode = … host_gpu = … }` block, the same block a lab VM carries (§5.2), for the build VM only. §5.1 validates it as a lab VM's — `passthrough` included, on the same terms — and the build VM gets the host GPU exactly as a lab VM does: `host_gpu` by name, else the host's default, with the render node, the loader filter, the PCI-filter layer and the host config's `qemu_binary`/`qemu_env` that choice entails; a `host_gpu` the host lacks warns and falls back as a lab's does. `vmlab template build` logs the pick (`host_gpu=<name>`). It is **never recorded** in the template's metadata: a clone's GPU is the lab's choice, and the sealed image keeps the profile's plain display for clones that declare none. The case is a variant whose install needs a working paravirtual GPU to complete — a Windows GPU driver package that verifies its kernel driver started.
- **Media** — additional ISO/floppy attachments for the build, including images built from folders (§6.3) — unattend files, driver media, agent installers.
- **Provision scripts** — the same Jarrah machinery as labs (§10): the build boots the source, the script drives the installer with keystrokes/screen matching, configures, and seals. The vmlab guest agent is installed by the guest's own unattended-install hook from the auto-attached VMLAB bootstrap ISO, and the build verifies its handshake before sealing. An `iso` or `scratch` build's provisions are the installer, so the build listens for the handshake for as long as they run, with no deadline of its own; **the deadline starts when they return**. A VM they leave running has two minutes more to answer; one they powered off, or one that has not answered by then, is shut down and booted once more from its disk alone (no media, no provisions), and that boot's agent has fifteen minutes. An install may therefore take as long as its provisions allow and either power off or stay up at the end. A `qcow2` or layered build verifies before its first provision, within ten minutes of boot.
- **First boot** — `first_boot = "<script>"` embeds a Jarrah provision in the template's metadata. It runs once on each clone, before the clone is reported ready, by whichever start reaches the clone first — `up`, `vm start`, `vm restart`, or a script's `start()` or `restart()` — with its output on that verb's stream, then the agent refresh §19.4 owes, then readiness. It runs one at a time per machine: a second starter, or a first-boot script restarting its own guest, leaves it to the run under way. A finished run writes `.vmlab/vms/<vm>/firstboot.done`; a failed one does not, so the next start runs it again.

Build flow: create working qcow2 → boot per template hardware → run build provision scripts → graceful shutdown → move qcow2 + metadata into the store under `<arch>/<name>/<version>/`. Metadata records both the baked `agent_version` and the host Jarrah surface version used by embedded first-boot scripts. A failed build leaves nothing in the store.

During working disk creation and sealing, `vmlab template stop` interrupts
image conversion and hashing. The build waits for that I/O to stop before
removing its working files. This also applies to hashing variant overlays.

Each selected agent binary requires a readable `VERSION` beside it. A missing,
blank, unreadable or `unknown` stamp fails the build with the path and rebuild
command, including when another agent on the bootstrap ISO has a valid stamp.

**Inspecting a running build.** The base build VM runs in a one-machine lab named `build-<arch>-<name>`, as a VM called `build`, under the supervisor rather than a lab daemon. While it boots, the supervisor serves that lab's control socket for inspection and input only, so `build-<arch>-<name>/build` is a machine reference the existing verbs take: `vmlab vm screenshot`, `ocr` and `find-image`, `vmlab console`, `vmlab vm sendkeys`, `mouse-move`, `click` and `drag`, and `vmlab machine capabilities`. Everything else — power, snapshots, exec, file copies, playbooks — is refused with `unsupported`: the build owns its VM, and the image it seals is what it built. The build log prints the reference once the VM's display is up, and `vmlab template status` lists every running build and push with it. A lab of that name already running under its own daemon keeps its socket; the build then says it cannot be inspected by name.

**Variants (§6.6).** A template block may declare `variant "<name>" { … }` children. Each takes `default`, `description` and `first_boot`; overrides of the base hardware (`profile`, `cpus`, `memory`, `firmware`, `tpm`, `secure_boot`, `display`, `cpu_model`, `accel`, `qemu_args`, and `nic`/`media` children); a build-only `gpu {}` replacing the template's, as `nic` does; and `provision`/`playbook` children, run in declaration order. §5.1 checks the names (the variant grammar, `base` reserved, no duplicates) and the default rule (exactly one `default = true`, or a lone variant); the build checks them again, because it reads its file without the lab validator.

On a definition with variants, `vmlab template build` builds and seals the base exactly as above, recording its `sha256` — but the base embeds no first-boot script: the template-level `first_boot` is each variant's inheritable default, and a variant's own `first_boot` overrides it. Then it builds the variants, the default first and the rest in declaration order (a failure stops the build, and a version holding several variants but not its default would be invalid metadata). Each variant build:

1. creates a linked overlay on the sealed base;
2. boots it with the variant's **effective** hardware — the variant block over the base's recorded metadata, so `secure_boot = false` really boots without Secure Boot. The template's installer media and extra disks stay with the base; its `qemu_args`, `gpu {}` and NICs carry over unless the variant declares its own;
3. verifies the agent and runs the variant's provisions and playbooks. **The build boot runs no first-boot script** — the base was sealed without being generalized, so there is nothing for one to specialize; first boot is for the variant's clones;
4. shuts down gracefully, as the base seal does;
5. rewrites the overlay's backing file to `../../disk.qcow2` (`qemu-img rebase -u`);
6. hashes the overlay and, under the store lock, installs it as `variants/<name>/disk.qcow2` with its block in `template.wcl` — `created`, `sha256`, `base_sha256`, the embedded `first_boot_script` with its `wscript_surface`, `agent_version`, and only the hardware the variant declares. Each block's `default` is rewritten to match the definition's.

Each variant uses a separate working directory and a lab named `build-variant-<hash>`, derived from the full installed reference including version and variant. Use the machine reference printed by the build or listed by `vmlab template status`. From the first variant through the last, the store refuses to remove or replace the base version, including removal with `--force` or by prune.

A failed variant build reports which variant failed and stops; the base and every variant installed before it stay installed, and no partial overlay or block is left behind. Progress names each variant as it starts (`building variant <ref>#<name> (n/m)`), and the running build's `template.list` entry carries it.

`vmlab template build <name>[@<version>] --variant <v>[,<v2>]` builds or rebuilds only those variants, onto the newest installed version or the pinned one, leaving the base and every other variant as they are. It refuses when the base is not installed, when the definition does not declare a named variant, and when the result would hold several variants but not the default. A rebuild replaces the overlay and its block together — the new overlay is staged inside the version directory, swapped in by rename, and the block written last, the old overlay put back if any step fails — and is refused while a clone is backed by the overlay it would replace, since a clone is a delta against those bytes.

### 6.2 Store, addressing, export

- Installation syncs staged files and directories before publishing a version or variant. The store syncs the destination directory after rename, including when replacing `template.wcl`. A failed final sync reports an error even though the change can already be visible.
- Store and archive metadata must import the embedded schema with `import <vmlab-meta.wcl>`. No other imports are allowed. Before publishing a version or replacing overlays during a pull, the store checks that the serialized metadata reads back with every field unchanged.
- **Which store.** In this order: `template_store` in the host configuration (an absolute path); `/var/lib/vmlab/templates` where it exists, unless `XDG_DATA_HOME` names another folder than `~/.local/share`; `templates` in the data folder of the account. `vmlab doctor` names the store and the step that chose it. A `template_store` folder that the account owns and that has no setgid bit is a store of this account alone. Each other one is shared, and so is the one below `/var/lib`.
- **A shared store** belongs to a group. Its folders are 2770 and its files 0440, whatever the umask is, set before the rename that makes a version visible, and `.lock` is 0660. So each member can read, replace and remove what another one installed, and can remove what a break of another one left. An account that may not use it gets an error and never another store: it is not in the group, it is in the group but its session or its daemon is older than that, or the folder has the wrong group or mode.
- **A template of another member never reaches the account of the one who uses it.** In a shared store each file of a version is opened from the folder of the store down and through no link, at each use and each start. A base disk has no backing file, a variant has exactly `../../disk.qcow2`, and neither has an external data file: `vmlab-disk` checks this on the file that it has open, and before `qemu-img` where that is the image tool. The metadata names the folder that it is in. A first-boot script runs only when the account agreed to exactly its text, by an install of its own or by `vmlab template trust`, and a changed text asks again. Writes, renames and removals start at open folders and follow no link either. A store of one account has none of these rules.
- **A version that a lab needs is not deleted.** Each account keeps a private list, `~/.local/state/vmlab/template-uses.json`, of the disks of its labs and the version that each one needs, running or stopped. vmlab writes it before it makes a disk on a template (a clone, a variant build, a freeze, a clone from a freeze, an imported worktree base) and at each start of a VM. In a shared store it also sets a mark, the empty file `.uses/<arch>/<name>/<version>/<uid>`. `template rm`, `template clean`, an overwriting import or pull and a variant that is built again are refused while a mark of another account is there, and the text names the account and nothing of its labs. `rm --force` passes over the own labs and over an account that no longer exists. For one that exists it needs `--used-by <account>` too. `clean` never passes over a mark. The supervisor corrects the list and the marks at its start, and a destroy does for its disks. A lab folder that is missing or cannot be read counts as used. `vmlab template uses` lists the entries, and `vmlab template uses --forget <lab folder>` drops those of a folder that was deleted (ADR-0024). `vmlab account upgrade` moves the versions of a private store into the shared one after a yes: each leaves a link at its old place, so no disk of a lab changes, and a break at any point leaves a store in which every version is found. Such a version is held for labs that are in no list, until `vmlab template uses --scan <folder>` has found them and the account says that these are all.
- **The private store stays beside a shared one.** Listing and lookup see both. The highest version wins, and the private one of two equal versions. An install that overwrites, a variant and a removal change the store that holds the version, and each new version goes into the shared one. A template with the mark `apple-derived` goes only into the private one. `template list` marks a version of the private store with `private`, and `--json` with `"private": true`.
- Store key is **arch + name + version**. References take the form **`<arch>/<name>[@<version>][#<variant>]`** — arch is mandatory, always explicit, never inferred from the host; version omitted means highest in the store; the `#<variant>` suffix selects one disk of a version that has variants (§6.6). `vmlab validate` rejects archless references.
- Each store entry's `template.wcl` records its hardware and provenance, baked agent version, and the Jarrah surface version used by embedded scripts. A missing surface version identifies a legacy pre-versioning template and is accepted. A host compiles a band of surfaces, a floor up to its own: a template recording a surface below the floor is refused with one message to rebuild it, and one recording a surface newer than the host's is refused by name with one message to upgrade vmlab — before any embedded script compiles, whether at a clone's first boot or as a layered build's source. Surface 2 adds `boot_id`, `wait_rebooted`, `eject_cdrom`, `logins`, `as_login` and `as_account` on the machine handle. Surface 3 adds host USB passthrough (§5.2.1): `lab.usb_devices()`, and `usb_attach`, `usb_attach_force`, `usb_detach`, `usb_detach_all` and `usb_attached` on the machine handle. Surface 4 adds console recording (§11.1): `record` on the machine handle, and the `Recording` handle it returns with `stop` and `path`. Surface 5 adds OCR options (§10.3): `ocr_opts` and `wait_for_text_opts` on the machine handle.
- **Authenticity.** vmlab makes no signature over a template and checks none. The `sha256` of a disk, its chunks and its manifests proves that the bytes arrived as the metadata that came with them describes, not who made them. A pulled version is as authentic as the registry repository it came from: the store records that repository in `pulled_from` from the reference the user gave, a registry reference resolves only to versions its own repository installed, and an embedded first-boot script runs only from a repository in `trusted_template_repositories` or an import with `--trust-scripts`. An imported archive is as authentic as the way it reached the host. `origin` records a build's source and is a statement, not evidence. It holds a source URL without its user information, query and fragment, where a download link carries a token: a build records it so, and a push and an export remove them again from metadata sealed before this rule.
- Store key components must each match `[a-z0-9][a-z0-9._-]*`, contain at most 128 bytes and exclude `..`. This applies to installation, lookup and removal, including `rm --force`.
- `vmlab template list / rm` manage the store. `list` shows each version's variants beneath it, the default marked and a stale one flagged; `rm <arch>/<name>@<version>` removes the version with all its variants, and `rm …#<variant>` removes that one variant (§6.6).
- Surface 6 adds template-declared logins (§19.2), recorded in `template.wcl` even when there is no embedded first-boot script. Older metadata schemas reject the new `login` blocks before they can report a surface-version mismatch. Templates declaring logins therefore require a surface-6 host.
- Surface 7 adds the matched screen dimensions and `mouse_click_match` (§10.3).
- `vmlab template export` produces a single portable archive (qcow2 + metadata, and every variant's `variants/<variant>/disk.qcow2` with the full `template.wcl`); `vmlab template import` installs one, refusing any variant whose overlay is not the one its block's `sha256` names or whose `base_sha256` is not the archive's base — the offline/sneakernet sharing path.
  Import accepts up to 4096 files and directories, 8 MiB of `template.wcl`, 128 GiB per other file, 256 GiB total logical file size (including sparse holes) and 16 MiB of decompressed tar headers, extension records and padding.
- The online sharing path is OCI registries (§6.4).

### 6.3 Media building

`vmlab` can build **ISO and floppy images from folders on disk**, declared inline in template/VM blocks (`media { type = "iso" from = "./unattend/" }`). Built images land in `.vmlab/` and are content-addressed so unchanged folders reuse cached images. Primary use: unattend/answer files, driver bundles, agent installers, payload delivery to guests with no network. A built image is shared by every machine that names the folder, so a guest never writes to it: an ISO is attached read-only, and a floppy, which is writable, is attached as the machine's own copy, kept with its disks.

`vmlab validate` checks optional media labels. ISO labels contain 1–32 printable ASCII characters. Floppy labels contain 1–11 ASCII letters, digits, spaces, underscores or hyphens and use uppercase for both caching and formatting. ISO builds reject any source path component inside the folder exceeding 64 UTF-16 code units to prevent Joliet truncation. Floppy builds reject case collisions within a directory and check the 224 root entries and data clusters, counting the label, VFAT long names and subdirectory growth.

Media builds follow symbolic links to regular files and directories. A directory cycle or a special file such as a FIFO or device stops the build with an error. The cache hashes the original bytes of each relative path, including names outside UTF-8.

The media cache directory has mode 0700. Images and machine floppy copies have mode 0600, including on reuse. Source permissions stay unchanged. Each successful media lookup or build collects interrupted builds and images last accessed at least 30 days ago, together with their seals.

### 6.4 OCI registry distribution

Templates are distributable through standard OCI registries (GHCR, Docker Hub, Harbor, a self-hosted registry on Hermes — anything speaking the OCI distribution API), as **OCI artifacts, not container images**:

- **Artifact identity.** The manifest carries a vmlab-specific `artifactType` (e.g. `application/vnd.vmlab.template.v1`), and all blobs use vmlab media types. A `docker pull`/`docker run` against a vmlab reference must fail fast as "not a container image" rather than half-work — that's the whole point of typing it. Conversely, `vmlab template pull` refuses manifests that aren't vmlab artifacts.
- **Registry limits.** Template and container pulls refuse a compressed layer total above `u64::MAX` bytes. Automatic versioning refuses a build when the next counter would exceed `u64::MAX`.
- **Layout.** Config blob = template metadata (the recorded hardware, profile, agent version and Jarrah surface version from `template.wcl`). Layers = the qcow2, **chunked**.
- **Chunking.** The qcow2 is split into fixed-size chunks — **default 512 MiB, configurable** — each pushed as one ordered layer blob with a chunk media type, compressed (zstd). Manifest annotations record chunk count, chunk size, total size, and the digest of the assembled image; pull reassembles in order and verifies the whole-image digest before installing to the store. Sizing rationale: GHCR (the expected primary home for templates) enforces a 10 GB per-layer limit *and* a 10-minute per-upload timeout — the timeout, not the size cap, is the binding constraint on realistic upstream bandwidth, and 512 MiB clears it with wide margin while keeping parallel transfer and chunk-granularity retry/resume cheap.
- **Chunk transfers.** Push streams each compressed chunk from disk on every attempt. Pull streams it to disk, refuses chunks over 1 GiB and stops if the response exceeds the declared compressed size. Each chunk must match its declared length and digest before assembly.
- **Manifest integrity.** Template pulls verify the digest of each manifest fetched by digest and each config blob before parsing it. A base manifest must list each variant name at most once.
- **Multi-arch.** A registry tag may resolve through an **OCI image index** keyed by platform arch — mapping the store's `arch` dimension onto OCI's native multi-platform mechanism. Consistent with §6.2, arch is always explicit: `pull` requires `--arch` (or an unambiguous single-arch manifest) and never silently assumes the host arch.
  The supervisor serializes index publication per repository. A push conditionally creates or replaces each index and moving alias, rereading and merging on conflict for up to three attempts. Concurrent publication from different supervisors requires a registry that honors HTTP write preconditions.
- **Addressing.** `vmlab template push/pull ghcr.io/<owner>/<name>:<version>` — registry tag = template version. Pulled templates land in the local store under their arch+name+version like any other; the originating reference is recorded in metadata, and with it the repository (`pulled_from`). The name and version are the publisher's statement, so a registry reference resolves only to a version pulled from its own repository or one built or imported locally, and a pull refuses a slot that holds a version pulled from another repository.
  The explicit registry is a DNS host, IPv4 address or bracketed IPv6 address with an optional port from 1 to 65535. A single-label host other than `localhost` requires a port. Repository segments start and end with ASCII letters or digits and allow interior `.`, `_` and `-`. Tags match `[A-Za-z0-9_][A-Za-z0-9_.-]{0,127}` and default to `latest`. Search skips malformed repository names and tags.
- **Versions and moving tags.** A build's version is its declared `version` plus a build counter, `<declared>.<N>`; a push writes that version tag and, when it covers every architecture already on the moving alias or the publisher passes `--allow-arch-removal`, points the alias at the same index — `latest`, or `latest-prerelease` for a pre-release. **`latest` is the authority on a repository's newest version**, not tag order: a repository can keep tags from a retired versioning scheme that sort above the current one (`24.04.20260520` above `24.04.4.2`). `vmlab template search` shows the version `latest` names and the arches of the index it points at, falling back to the highest version tag only for a repository with no `latest`.
- **Catalog search limits.** After filtering by name and removing duplicates, `template search` resolves at most 128 repositories per namespace. Resolution shares a limit of 1,024 HTTP requests per namespace, including pagination, authentication, retries and redirects. Exceeding either limit fails that namespace and suggests narrowing the query.
- **Version pins.** A registry reference whose tag is not an alias is a pin, resolved against the published tags before pulling: (1) a pin that `latest`'s version falls under — equal to it, or a dot-component prefix of it — resolves to that version, so `24.04` and `24.04.4` both name what `latest` names, and a newer pre-release under the pin does not displace it; (2) otherwise the highest tag under the pin with as many components as `latest`'s version, so a pin on an older line skips the tags of a scheme `latest` no longer uses; (3) otherwise the highest `<pin>.<N>`, else the exact tag — the whole rule when the repository has no `latest`, and the rule the local store applies offline. A full version tag of either scheme still names itself. Once the registry resolves a tag to a concrete version, only that exact version satisfies the cache lookup. A local sub-build cannot replace it.
- **Variants (§6.6).** A push of a version with variants pushes the base as above and then **each variant as a manifest of its own**: its layers are the base's chunk layers, in order, followed by the variant overlay's chunk layers, on one running chunk index, each layer annotated with the part it belongs to (`base` or `variant`). Manifest annotations record how many leading layers are the base's and each part's assembled digest, size and chunk count; there is no whole-image digest, because the layers do not assemble into one image. The config blob is the variant's **effective** metadata plus a `variant` object carrying its name, `default`, `description` and the `base_sha256` it was built on. Registries hold blobs by digest, and the base's chunks are already there, so **a variant uploads only its overlay's chunks**; the push reports, per part, how many chunks it uploaded and how many the registry already held. A stale variant is refused before anything is uploaded.
  - *Tags and discovery.* A variant's manifest is tagged **`<version>--<variant>`** (a version never contains `--`, and a variant name never starts with `-`) and merged into that tag's per-arch index exactly as the base is into its own. The tag is for people and for `docker`-style inspection; the puller does not need it. **The base's per-arch manifest names its variants**: their names in order, the default, and each variant manifest's digest, as annotations. Annotating the base manifest rather than adding entries to the version tag's index keeps that index what every client already reads — one entry per arch — so a client that predates variants resolves the tag exactly as before, and a moving alias (`latest`) needs nothing of its own: `latest#win3d` reads the base manifest `latest` points at and follows its digest. `<version>--<variant>` tags are never versions: pin resolution and `template search` skip them.
  - *Pull.* `vmlab template pull <ref>#<variant>`, and a lab's registry reference with `#<variant>`, fetch the base, **the default variant** and the variant named; a bare reference fetches the base and the default; `--all-variants` fetches every variant. The default always comes along so that a bare reference resolves in the local store to the same variant it resolves to in the registry — a version holding a lone non-default variant would otherwise make that variant the default. A base the store already holds with the same digest is not downloaded again, nor a variant it holds with the same digest: only the missing overlays' chunks are fetched, and each arriving variant's block is merged into the local `template.wcl`, keeping the variants already installed. A variant the store holds with **another** digest — rebuilt and pushed again onto the same version — replaces the held overlay only when no clone in any registered lab is backed by it, the same in-use check a variant rebuild and `template rm` make: a clone is a delta against the overlay it was made from. While one is, a pull that only brought that variant along as the default keeps the held overlay and fetches the rest, and a pull that asked for it by name or with `--all-variants` is refused, naming the machines. Before downloading chunks, the puller checks that each incoming variant's manifest and config blob both name the base's whole-image digest. Each overlay is reassembled into `variants/<variant>/disk.qcow2`, verified against its own digest and against the base it names, and set to the relative backing `../../disk.qcow2`. A lab whose machines name variants of one registry reference fetches them in one pull of that reference, and a machine naming a variant the store's copy lacks is a pull of that variant even when the version is cached.
  - *Older clients.* A client that predates variants pulling the version tag gets the base manifest — the base's chunks alone, its whole-image digest, a config blob it reads as before — and installs a valid base-only template; the variant annotations are annotations it ignores. Pointed at a `<version>--<variant>` tag, it refuses the manifest for its missing whole-image digest rather than assembling base and overlay into one image.
- **Lab references.** A lab's `template =` may be a registry reference with an accompanying explicit `arch`; `vmlab up` pulls it if absent from the store (and never re-pulls implicitly when present — updates are explicit via `pull`).
- **Auth.** Standard registry authentication, reusing existing Docker-style credential configuration/helpers where present so `ghcr.io` logins already on the machine just work. `vmlab template login` provided for standalone setups. Concurrent vmlab logins serialize Docker config updates and refuse to overwrite external edits detected before replacement. Login syncs the new config before replacement and its directory afterward.
  A transfer request can retry once with a fresh Bearer token independently of its two transient retries. A failed push suggests login only for a terminal 401 from the registry or its token service.
  Only a direct registry 401 can trigger a Bearer token request or update the token cache. Login and transfers send available Basic credentials to the token realm on the registry origin or a separate HTTPS service named in that challenge. Token requests reject URL credentials and redirects. Direct connections to separate realms require public addresses. When a proxy applies, it resolves the destination and enforces address policy.


### 6.5 The `scratch` template

`template = "scratch"` is a reserved pseudo-template meaning **no backing image**: the VM gets a freshly created blank qcow2 instead of a linked clone, and there is no template layer in the hardware inheritance chain (precedence collapses to VM block > profile). Intended for VMs that should start with no OS at all — testing OS builds, installer development, bare-metal-style experiments.

Because nothing is inherited or fetched, validation requires three things a normal template would otherwise supply: an explicit `arch` (which selects the QEMU system emulator — never inferred, consistent with §6.2), a `profile`, and a primary `disk` size. Boot media is the user's problem by design — typically a `cdrom`/floppy attachment, often built from a folder (§6.3). `scratch` never appears in the store, cannot be pushed/pulled, and `template build` blocks may also use it as their source for building templates from pure installer media.

### 6.6 Template variants

A template version has one **base** disk and zero or more **variants**. A variant is a named, sealed disk state built from the base. The motivating case is Windows: the base is installed and updated but **not** sysprepped; variant `standard` runs only the generalize, and variant `win3d` installs a GPU driver package and then generalizes, with `secure_boot = false`. The shared install is stored and built once and each variant costs only its delta. Every template built without variants is **base-only** and behaves exactly as it always has. The word is *variant* everywhere — "snapshot" means a VM snapshot (§7.3). See ADR-0017.

**References.** `<arch>/<name>[@<version>][#<variant>]`. A variant name is `[a-z0-9][a-z0-9-]{0,31}`. `base` is reserved: it names the base disk and is never a variant's name. A registry reference takes the same suffix after its tag or digest (`ghcr.io/owner/windows-11:26100.1742#win3d`); the arch still comes from the VM's `arch` (§6.4).

**Resolution.**

| Reference | Template with variants | Template without variants |
|---|---|---|
| no `#` | the **default variant** | the base, as before |
| `#<name>` | that variant; an unknown name is an error listing the template's variants | an error: the template has no variants |
| `#base` | the base, **in build contexts only** — a variant build or a layered `from`. A lab machine referencing it is refused, because the unsealed base would give every clone the same identity | the base, everywhere |

Exactly one variant carries `default = true`; a lone variant is the default without it. Two or more with no default, or with several, is invalid metadata: the build refuses to write it and the store reader reports the version as unreadable. `vmlab validate` and `up` refuse a reference that does not resolve, naming the template's variants.

**A variant-bearing base is never cloned by a lab.** A build whose definition declares variants installs its base first, then each variant, so a version can hold the base with no variant installed: before its default variant lands, for good when every variant build failed, or once its overlays are gone. Such a base is unsealed, and it must not read as base-only. Its `template_meta` therefore records `variants_expected = true` — the build writes it on the base whenever the definition declares variants, and the store sets it on any version that has carried a variant. A version with the marker and no default variant installed refuses every lab reference, bare, `#<name>` and `#base` alike: the message names the template, says its variants are not built yet (or that its default is not installed), and gives the fix, `vmlab template build <name>@<version> --variant <variant>`. Build contexts keep `#base` and `#<name>`, so the `--variant` build and a layered `from` still work; a bare build reference is refused too, as it would name the missing default. `vmlab template list` shows such a version as `variants not built` (or `default variant not built`).

**Store layout.**

    <root>/<arch>/<name>/<version>/
      disk.qcow2                       # the base
      template.wcl                     # template_meta, with a variant block per variant
      variants/<variant>/disk.qcow2    # qcow2 overlay; backing file "../../disk.qcow2", format qcow2

A variant's overlay holds only its delta from the base. The backing path is relative, so moving the store or importing an export keeps it attached. A version counts as installed only when `template.wcl` exists, as before; a variant counts only when both its block in `template.wcl` and its overlay exist.

**Metadata.** `template_meta` gains `variant "<name>" { … }` child blocks. Each records `created`, its overlay's `sha256`, the `base_sha256` it was built on, optionally `default`, `description`, `first_boot_script`, `wscript_surface` and `agent_version`, and any overrides of the base's hardware fields (`profile`, `cpus`, `memory`, `firmware`, `tpm`, `secure_boot`, `secure_boot_keys`, `display`, `cpu_model`, `accel`). The build's `gpu {}` is not among them — neither the template's nor a variant's is recorded (§6.1). A variant's **effective metadata** is the base's `template_meta` overridden field by field by the variant's own fields. Everything downstream of a resolution — the hardware chain (§5.2, ADR-0008), first boot, the Jarrah surface check (§6.2) and agent staleness (§19.4) — reads the effective metadata of whatever the reference resolved to. A variant whose `base_sha256` is not the base's `sha256` is **stale**: it is refused with a message to rebuild the variant, so a rebuilt base never has an old delta replayed on top of it. A base that records no `sha256` vouches for no variant.

**Clones.** A VM's primary disk is a linked clone backed by the absolute path of the resolved disk: the variant's overlay, giving the chain clone → variant → base, or the base for a base-only template. `clone-source` records the full reference text including `#<variant>`, so a changed variant refuses reuse exactly as a changed pin does (§7.1). `vmlab status -v` shows the variant each VM runs, including the default a bare reference picked. Removal is guarded per disk: a variant backing a clone cannot be removed, nor the version whose base or any variant backs one, unless `--force`. Removing a version removes all of its variants; removing one variant is refused for the default while others remain and for the last one, either of which would let a bare reference fall through to the unsealed base.

**Building and distribution.** How a `template {}` block declares variants and how a variant build boots, seals and records one is §6.1's to say — including that a variant's build boot runs no first-boot script and that `--variant` rebuilds one variant in place. A push carries the base and every variant over a registry, each variant as its own manifest that lists the base's chunks and then its overlay's, so the base uploads once; a pull fetches the base and the default variant, plus any variant named, and merges what arrives into the version already held (§6.4). Export and import carry `variants/` and the full `template.wcl`, and import verifies each variant against its digest and its base (§6.2). The `variants_expected` marker rides the base's config blob, and pull and import keep it; a client that predates the marker pulls such a base as an ordinary base-only template.

---

## 7. VM lifecycle

### 7.1 Clones

Before creating a linked clone, vmlab records its dependency in the account's
`template-uses.json` and marks shared versions by uid under `.uses` (§6.2).
These marks protect stopped labs too. Overriding another existing account's
mark requires both `--force` and `--used-by <account>`.

`vmlab up` creates each VM's disk as a qcow2 **linked clone** backed by the template image in the store (for a template with variants, the selected variant's overlay, itself backed by the base, §6.6; `scratch` VMs get a blank qcow2 instead, §6.5). Clones live in `.vmlab/` and are disposable: `destroy` deletes them; `down` powers off but keeps them. Templates are never written to by labs; deleting a template that backs existing clones must be refused (or require `--force` with a clear warning). A clone is made under the store's shared lock, and a removal or a prune checks for clones under its exclusive lock and deletes under the same hold, so a clone made while a removal runs is either seen by it or fails on the missing disk.

**Disk directories on btrfs are NOCOW.** A qcow2 on a copy-on-write btrfs gains an extent with every guest write and every online snapshot, which writes the guest's RAM into the same file (§7.3); tens of thousands of extents slow a snapshot of a large guest to minutes. So when a machine's disk directory (`.vmlab/vms/<vm>/`, `.vmlab/containers/<name>/`) is on btrfs, the lab daemon sets NOCOW (`chattr +C`) on that directory before its first disk is created — at `up`, `vm start` and a worktree's freeze clone (§21.2) — and says so in one line. The decision is a value over a filesystem probe (ADR-0003). btrfs applies the flag only to files created after it is set, and vmlab never changes an existing file's attributes: disks already in the directory keep copy-on-write, and the line names them. NOCOW files lose btrfs's data checksums and compression, and a btrfs snapshot of the subvolume still shares their extents until the next write; the host config's `btrfs_nocow = false` opts out. `vmlab validate` says what `up` will do. Off btrfs nothing changes.

**`up` runs the lab file as it is on disk now.** A lab daemon reads `vmlab.wcl` once, when it starts. A full `down` reaps it, so the next `up` starts a fresh one; but a daemon outlives a partial `down`, a `vm stop` of every machine and a failed `up`, so a daemon from an earlier run may hold a version of the file the user has since edited. Every verb that builds a machine from the daemon's configuration — `up`, `pull`, `vm start`/`restart` and their container spellings — compares a digest of what the file declares now (the typed model, so a comment or whitespace edit does not count) with the digest the daemon reports in its status projection. When they differ and no machine of the lab is running and no download is in flight, the verb replaces the daemon (the `lab.restart` path) before doing anything else, and says so in one line. The restart names the daemon the verb read its status from (its pid, which the status projection carries), and the supervisor replaces that daemon only: when two verbs decide against one daemon, the second finds the successor the first started, leaves it and whatever it is booting alone, and checks it against the file like any daemon it finds. A replacement is not a `destroy`: clones, snapshots, `.vmlab/state.json` and the workspace ledgers all persist. When a machine is running (or starting, stopping or suspended) or a download is in flight, the daemon cannot be replaced — a fresh daemon cannot adopt a running QEMU or a transfer — so the verb asks the running daemon to **reload** the file instead (`lab.reload`). The daemon reads the file afresh and computes a reload plan, a value (ADR-0003) diffing the declaration it runs against the one on disk, machine by machine:

- **A machine that is not running** and whose block changed is rebuilt from the new declaration in place: hardware, `qemu_args`, `hyperv`, provisions and playbooks, `depends_on`/`depends_on_provision`, `agent_update` and every other machine-level field. Its disks, `state.json` record and MACs persist; §7.1's clone-source rule still applies to a changed template.
- **A running machine** whose block changed keeps running on the declaration it was started with. It is **pending**: `up`, `vm start` and `status` name it, and it picks up the new declaration the next time it boots — `vmlab vm restart <m>` (or a stop and a start) rebuilds it between the stop and the start. A boot verb aimed at a pending running machine says so rather than claiming the change is live.
- **A machine added** to the file is built and joins the lab; **a machine removed** is dropped once it is not running (pending until then). Its disks stay until `vmlab destroy`.
- **Forwards and container ports** are re-planned and reinstalled for every running machine, and **`on {}` handlers** are swapped, live. A change to a container's `port {}` blocks alone therefore does not make it pending. Shares the lab's `smbd` exports are lab-wide and fixed when it starts: when a reload changes that export set and nothing runs, `smbd` is stopped and the next boot starts it on the new set; while a machine runs it keeps serving the old set, and the reload says so rather than refusing. For a newly added VM, `up` names each SMB share missing from the retained exports and advises running `vmlab down` followed by `vmlab up`.
- **Network changes** cannot apply while the lab runs: adding, removing or changing a segment (subnet, NAT, DHCP, DNS, MTU, routes, `global`, `connect`), and a NIC's segment, static IP, MAC or `gateway` flag, a NIC added or removed, and an added machine that needs a static IP, a gateway NIC, a global segment or a segment the running network never assembled (the first `nat = true`). A worktree freeze or isolation change (§21) also still needs the daemon replaced. A removed machine's NICs are not a network change. The reload applies nothing, and the verb refuses, naming each such change and `vmlab down` as the way forward.

`up`, `pull`, `vm start`/`restart` and their container spellings print one line per machine rebuilt, added, dropped or left pending. Quietly running an old declaration is still the failure this rule exists to prevent: every machine is either on the file as it is on disk now or named as pending. A download in flight for a machine the reload would rebuild makes that machine pending too. `vmlab validate` always reads the file afresh in the CLI and needs no daemon.

**A clone cannot change template.** A linked clone is an overlay on the template image it was made from, so the template reference it was cloned from is recorded beside it (`.vmlab/vms/<vm>/clone-source`). When the lab file names a different template (compared as written: an unpinned `<arch>/<name>` keeps its clone across newer builds of that template; a changed reference, version pin, `#<variant>`, registry arch, or a switch to or from `scratch` does not) while the clone exists, `up` refuses before downloading or starting anything and `vm start` refuses to boot it; neither boots the old template nor deletes the clone. The refusal names both references and the way forward: `vmlab vm destroy <vm>` (or `vmlab destroy`), or putting the template line back. A container's `image =` line is not a clone and keeps its §18 rule: editing it clears the pin, and a writable layer made over another image is refused the same way.

### 7.2 Power operations

`start`, graceful `stop` (guest-agent shutdown, falling back to ACPI, falling back to a QMP `quit` that flushes the disk caches, falling back to hard kill after a timeout), `force stop`, `restart`. **A guest still booting is stopped through its agent too**: `up` returns before a clone's agent answers, and a stop that skipped the agent rung then would end, for a guest that ignores the power button, in the quit — a power cut. So where the template sealed an agent and it has not answered yet, the stop waits for it before asking: up to a minute, then ACPI, on a guest whose profile has `acpi_shutdown` on; as long as readiness itself would wait (§7.4), with no ACPI rung and two minutes for the guest to power off, on one whose profile has it off (macOS, §5.3). A machine with no sealed agent goes to ACPI at once, as before. The rungs and their waits are a value computed before the ladder starts (ADR-0003). Two keys on a `vm` or `container` block order `up`, each a list of VM or container names:

- **`depends_on`** is start order. A machine starts once every machine it names is **ready** (a VM's agent answers, §7.4; a container passes its healthcheck, §18). It does not wait for their provisioning. Machines whose dependencies are satisfied start in parallel. `down` stops in the reverse of this order.
- **`depends_on_provision`** is provisioning order. A machine's first provision or playbook step waits until every machine it names has finished all of its own steps. It does not delay the machine's start: the two can boot together. A named machine with no steps counts as finished once it has started and is ready, so a dependent never provisions against a machine that has not come up.

Without `depends_on_provision`, machines provision in parallel, each running its own steps in file order once it is ready, and their output is prefixed with the machine's name. `up <subset>` pulls in what the subset names through either key, saying so. The first failed step fails `up` and cancels the steps still running; `up` returns once every step has finished. `up` does not wait for a machine nothing waits on to become ready: it returns once that machine has started, so an `exec` straight after it can find the guest still booting and fail with the agent not answered yet. **`up --wait`** closes that gap: before it reports the lab up, it waits, in parallel, until every machine it brought up is ready, each within that machine's own ready timeout, and a machine that is not ready by then fails `up` by name. `up --wait` also prints a line for each restart of a guest, counted from the machine's start and through every wait, such as `t: guest restart #1 after 42s`; a restart does not extend the ready timeout, and a failed wait names the number of restarts. Restarts that vmlab asks for, and those while the machine's own first-boot or provision script runs, are not counted. A guest that can never answer (no agent channel, or a template that sealed no agent) counts as ready once it runs (§7.4), so it never holds the wait. A step that drives another machine through the lab handle (stand up the DC, then join the member) declares the order it needs with `depends_on_provision`.

**A guest can put itself to sleep.** QEMU's q35 machine advertises ACPI S3, and a Windows client edition takes it after an idle timeout: QEMU stays alive holding the guest's memory, the vCPUs stop, and nothing in the guest — the agent included — answers. The lab daemon follows QMP's `SUSPEND` and `WAKEUP` and reports such a VM as **`suspended`**, a power state of its own beside `stopped`, `starting`, `running` and `stopping`, in `vmlab status`, the status projection and Jarrah's `state()`; `vm.suspended` and `vm.woken` (carrying who woke it) go on the event log. It is never read as stopped. While a VM is suspended:

- `vmlab vm start` **wakes** it (QMP `system_wakeup`) rather than booting a second QEMU, and returns once it runs again;
- anything that needs the agent (`exec`, `shell`, `cp`, …) fails at once with a `conflict` error that names the state, the wake, and `prevent_sleep` — never a handshake timeout;
- a graceful stop and an online snapshot restore wake it first; an online snapshot capture refuses, since waking would change what it captures.

A macOS guest on the M1 (`board = "j274"`, profile `macos-m1`) that takes its system sleep is `suspended` in the same way (card #3095). A key and the pointer wake it as well, and one key or one move of the pointer brings its picture back (card #3105). `vmlab vm start` does too: a person asks for that wake, so vmlab-hv presses and releases Shift on the machine's USB keyboard, and wakes the guest through its SMC where the guest left the wake by USB off. An alarm that the guest set in its clock wakes it when the clock's chip reaches it. An alarm whose second passes while the guest is awake is over, and ends no later sleep. The counter of its CPUs goes on in the sleep, as on a real M1, and macOS takes the time asleep from it, so the guest's clock is right after a wake (card #3118). A pause by vmlab still stops that counter.

**`prevent_sleep = true`** on a VM keeps it awake: the daemon issues `system_wakeup` the moment the guest suspends, and `vm.woken` records that the guest tried to sleep and was woken. It is runtime policy the daemon applies, not hardware — the guest still sees S3 advertised — so it is declared on the `vm` block alone, default false, and never resolved through template or profile (§5.3's chain resolves hardware). The template build VM (§6.1) always runs with it on: a build is unattended, and a sleeping build VM is indistinguishable from a hung one. A container micro-VM never sleeps (vmlab's own init is its whole userland), so a `container {}` block does not take the field.

### 7.3 Snapshots

`vmlab-disk` linked clones record the backing format used to read the base.
Inspection and conversion follow recorded formats at every layer. Raw ends
the chain. Use the disk CLI's `--format raw` for guest-controlled raw input
to clone, inspect, resize, convert, read, write or benchmark an image.
Automatic detection is for trusted unlabelled images only.

New space on a grown qcow2 disk reads as zeros, including after a rebase.
`vmlab-disk` refuses growth if any internal snapshot lacks a recorded disk
size. Restoring such a snapshot would keep the larger size and could expose
saved VM state or backing data to the guest.

For raw and qcow2 images, `vmlab-disk` holds an exclusive advisory file lock
while writing. A second writable open by the hypervisor or the disk CLI
fails immediately. Read-only inspection remains available and may see
changes in progress. External tools must honor the same lock to participate.

Snapshot deletion runs exclusively against capture and restore on the same
machine, including across vmlab-hv control connections. Other machines can
still access lab state while deletion waits on the hypervisor or disks.

Both **online** and **offline** snapshots are required:

- **Offline** (VM powered off): disk state, and with it the two things a powered-off VM keeps outside its disks — the UEFI variable store and the TPM's permanent state (and, for macOS 27 on the Apple M1 machine, the state of the user's key bags and the fields of `sep_session`) — so a restore gives back boot entries, enrolled keys and sealed secrets that match the disk. No RAM or device state. An offline snapshot taken before vmlab kept these holds disk state only, and restoring it leaves both as they are.
- **Online** (VM running): disk + RAM + device state, taken without stopping the guest beyond the unavoidable pause.
  If a virtio queue worker stops or fails to acknowledge the snapshot barrier, vmlab-hv reports a device error on save or restore.
  Online restore rejects negotiated virtio-pci features the device no longer offers and malformed queue records for virtio block, sound, console and in-process filesystem devices.
  vmlab-hv binds an online snapshot to the machine description it was taken under (its digest), and refuses to load it into any other: a device, disk, share, memory size, CPU count or firmware file that changed makes it unrestorable. Each online snapshot records that digest, and `vmlab snapshot list` marks one unrestorable when it differs from the digest of the description the machine was last started with. The comparison is with the last start, so a change made since the machine stopped shows only after its next start. A snapshot recorded before vmlab kept the digest is not checked. The digest names the guest files of vmlab's own install by their place in an install in the home, so an update, which changes the version in the path of an install for the whole machine, does not change it. The attachment of a NIC is in it: a snapshot taken without the network fast path restores with `fastpath = "off"` in the host configuration.
  On x86_64, vmlab-hv locks the VM's OVMF variable store exclusively. Restore needs write access to its directory to replace the store atomically. A host crash during replacement leaves either the old store or the complete snapshot store.

Every snapshot records the VM's **power state at capture time**. Restore must do the right thing: restoring an online snapshot resumes the VM running exactly where it was; restoring an offline snapshot leaves the VM powered off. An online restore of a stopped machine starts its hypervisor with the CPUs paused and lets them run only once the snapshot is loaded, so no guest boots from the present disks or reaches the lab network first, and a container's image entrypoint does not run against its host volumes, which the load does not roll back (§18). A failed load stops the machine again. Snapshots are named, listable, and deletable per VM; a lab-wide snapshot verb captures all VMs (and containers, §18) in a lab under one name (consistency across VMs is best-effort, not coordinated — document this). The lab-wide restore is coordinated where the capture is not: it rewinds the machines one after another and leaves each online snapshot's guest paused after its load, and every restored guest runs again only once the last machine is loaded, so no machine at the snapshot's time talks on the lab network to one still at the present. A machine whose restore fails stops the lab-wide restore there, and the guests loaded before it run all the same.

Snapshots use **qcow2-internal snapshots wherever the mechanism supports the case**, keeping the on-disk footprint to the clone file itself; external snapshot files are permitted only where internal snapshots cannot deliver the behavioural contract above. Either way the mechanism must coexist with the linked-clone backing chain, and the contract — not the mechanism — is what binds. Shared folders (§7.5) stay snapshot-compatible on both transports: SMB carries no device state at all, and virtiofs shares transfer the virtiofsd session state through the snapshot's migration stream. On a host whose virtiofsd predates that transfer (§7.5), online capture and restore of a machine with virtiofs devices refuse, naming the virtiofsd release that has it; offline snapshots are unaffected. Host USB devices (§5.2.1) do not travel the same way: online capture of a VM holding any is refused, naming them, and an online restore detaches them first.

**The guest clock after a restore.** A restored online snapshot resumes at the time it was captured, so a guest restored a week later believes it is a week ago: TLS, Kerberos and anything that checks a certificate or a ticket break until the guest's own time sync catches up, if it has one. Each machine declares how vmlab treats its clock with `clock`, on the `vm` or `container` block alone, never resolved through template or profile (it is runtime policy plus the RTC's start, not hardware):

- **`"host"`** (the default): the RTC runs from the host's time, and every time the lab daemon handshakes with the machine's agent — the first handshake after a start, after a reboot inside the guest, after the agent restarts — it reads the guest's clock (`get_time`) before handing the connection to anyone and, when the guest stands more than 2 s from the host, sets it to the host's (`set_time`) and emits `machine.clock_drift` naming the machine, the drift in milliseconds, both times and whether the set succeeded. A reboot inside the guest keeps the RTC the guest last wrote rather than the host's, so this is what brings back a guest that rebooted with a wrong one. An agent without `get_time` (the legacy tier, an agent older than the feature) is not checked: `machine.clock_unchecked` says so once per start. After an online restore the lab daemon waits up to 60 s for the restored guest's agent and sends it `set_time` with the host's current time. A clock that cannot be set (no agent answered, the agent predates the `set_time` feature, or the guest refused) does not fail the restore: `vmlab snapshot restore` prints a `WARNING:` naming the machine and the reason, and the restore succeeds. An agent baked into a template before `set_time` existed is replaced by `vmlab machine repair-agent` or `up`'s agent update (§19.4).
- **`"snapshot"`**: a restored guest keeps the time it was captured at.
- **An RFC 3339 date-time** such as `"2020-01-01T00:00:00Z"` (any offset, converted to UTC): the machine's RTC starts at that instant on every boot (QEMU `-rtc base=`) and runs forward from it, for testing time-dependent software. vmlab never sets the clock of such a machine, after a restore included. A guest that syncs its own time over the network (NTP, w32time) can still move it; vmlab does not stop that.

**The RTC holds UTC.** Every guest that can read it so does: Linux by default, and Windows on the Rust agent because vmlab tells it to — the bootstrap `install.cmd` sets `HKLM\SYSTEM\CurrentControlSet\Control\TimeZoneInformation\RealTimeIsUniversal = 1` (`REG_DWORD`), and `vmlab-agent` ensures the same value idempotently at every start, so a template built before either did gets it through `up`'s agent update or `vmlab machine repair-agent` (§19.4). Windows reads the flag only at boot, and the running kernel offers no way to change its mind, so the boot in which the agent first sets it still treats the RTC as local time — it read it as local at that boot, and whenever its clock is set during that boot (the host's own `set_time` included) it writes local time back into the RTC. A guest that first gets the flag from the agent is therefore wrong twice: during that boot (by its UTC offset one way), and after its next reboot inside the same QEMU process (by its offset the other way, the RTC holding the local time it wrote). Under `"host"` both are corrected by the handshake check above — after a push into a Windows machine the lab daemon also sends the new agent `set_time` once — and from the boot after that the flag and the RTC agree. A template that has the flag set before it is sealed has neither window. Guests that cannot read the RTC as UTC — DOS, Windows 9x/ME, NT4 through XP/2003 — carry `rtc = "localtime"` on their profile (§5.3: `windows-9x`, `windows-xp`): their RTC starts at the host's local time (QEMU `-rtc base=localtime`), and a fixed instant is converted to the host's local wall-clock time at that instant for `base=`. Such a guest is right where its time zone matches the host's; vmlab sets no guest time zone.

Anything else is a validation error. An offline restore is unaffected: the machine boots later with its RTC set as above. A lab-wide restore applies this per machine. `snapshot.restored` (§8.1) carries the outcome for an online restore as `clock`: `set`, `kept` (`"snapshot"`), `fixed` (a date-time) or `not_set` (it should have been set and could not, the reason going to the daemon log and the CLI warning).

### 7.4 Guest agent

`vmlab-hv` creates the host Unix sockets for UART and virtio-serial ports
with owner-only permissions. On every connection, including reconnects, it
checks that the peer has the hypervisor's effective host UID before passing
any bytes or reporting the port open to the guest.
If a virtio-serial client disconnects and another connects while the guest
has no control receive buffers, the guest receives the close before the
reopen when it supplies buffers again. Repeated reconnects during that
interval can share one close and one final open notification per port.

The lab daemon hands each interactive terminal to its client through an
owner-only Unix socket. Only a client with the daemon's effective host UID
can claim the session, within one minute of opening it.

The vmlab guest agent (`vmlab-agent`, one multiplexed virtio-serial channel — `vmlab.agent.0`) is the channel for: readiness detection, interactive terminals, streaming command execution with captured stdout/stderr/exit code, digest-verified file transfer in both directions, log tailing, metrics, clipboard, reading and setting the guest clock (`get_time`, `set_time`, §7.3), structured OS info, per-NIC IP address reporting, and graceful shutdown/reboot. Template builds stage the agent binaries plus an install script on an auto-attached **VMLAB bootstrap ISO**; the template's unattended-install hook (cloud-init runcmd, installer late-commands, autounattend first-logon) runs the script, and the build verifies the agent's handshake before sealing. A VM without an agent still works for screen-driven automation but never reports **ready** — provision scripts targeting it must rely on screen/time waits.

**The legacy tier.** A profile names the agent channel's device with `agent_transport`: `"virtio-serial"` (the default, above), `"isa-serial"`, or `"none"` (no agent is possible; the guest is screen-driven and never reports ready). With `isa-serial` the same host socket is wired to a 16550 UART on COM1, the serial console log moves to COM2, and the guest runs **`vmlab-agent-legacy`** (`guest/agent-legacy`): the same wire protocol, in C89 because Rust has no supported target for NT4 through XP/2003, Windows 9x/ME or DOS. It advertises two features, `exec` and `set_time` (§7.3), and refuses every other open by name on the channel that asked, so every surface degrades truthfully — readiness, `vmlab exec`, `os_info` and the stop ladder work; a terminal, `vmlab cp` and `repair-agent` say what is missing. A `logon` on an exec is refused: nothing in that tier mints one. On Win32, closing an exec keeps the agent responsive even when a descendant holds the stdin pipe open without reading it. Two limits are deliberate: QEMU times UART transmit to the baud rate (about 11 KB/s at 115200), which is why no file transfer is offered; and DOS runs one program at a time, so on DOS the agent is the foreground program, output arrives after the command exits, stdin is acknowledged and discarded, and the agent answers nothing else while a command runs. The bootstrap ISO carries the three legacy builds (`legacy/nt`, `legacy/9x`, `legacy/dos`, 8.3-safe because DOS reads no Joliet) with an install script each; `install.cmd` defers to the NT one on a 4.x/5.x kernel. A Linux guest too old for virtio-serial needs no C agent: `vmlab-agent` takes COM1 itself when the VM has no virtio-serial controller, with its full feature set at serial speed. **TempleOS** joins the tier in its own language (`guest/agent-templeos`): HolyC, compiled by the guest, one task polling the same UART and advertising `exec` alone. A command there *is* HolyC source, which `ExePrint` compiles and runs. It cannot ride the bootstrap ISO, because TempleOS reads no ISO 9660 and has no network, so the one way in is the screen: `vmlab::templeos_agent_script()` returns the source as statements to type, and the provision that types them registers the agent in `~/MakeHome.HC.Z`, which `StartOS.HC` includes at every later boot. A command's output is captured by a hook the agent adds to the kernel's StdOut key-device chain, ahead of the DolDoc one: while a command runs it claims whatever the agent's task prints, which needs no window or document, and the DolDoc markup is reduced to the text the screen would show. A compile error or an uncaught exception is exit code 1 with the OS's own report as the output.

On DOS, `INSTALL.BAT` asks the agent to register itself once in `FDAUTO.BAT` if present or `AUTOEXEC.BAT` otherwise. DOS exec runs a program directly, trying `.COM` then `.EXE` for a name without an extension. The command tail including separators is limited to 126 bytes. A missing program returns 127 and other launch failures return 126 with a diagnostic on stderr. Built-ins, batch files and shell syntax require explicit `COMMAND.COM /C`, whose status is the shell's own.

TempleOS permits only JSON whitespace after the control object. It decodes
ASCII escapes in command strings, rejects malformed `\u` escapes and
`\u0000` (which would terminate a string), and substitutes `?` for each
non-ASCII `\u` escape.

The legacy C and TempleOS agents accept only `powerdown`, `reboot` and
`halt` for shutdown. A missing or invalid mode returns an error without
acknowledging shutdown or changing power state. DOS flushes disk buffers
before reset or power-off and treats `halt` as power-off.

The legacy C agent accepts up to eight nested JSON objects or arrays,
counting the root. Channel IDs and available output credit fit in 32 unsigned
bits. An overflowing window adjustment reports an error and leaves credit
unchanged. Windows rejects invalid UTF-8, including overlong sequences,
before converting exec arguments, environment entries and paths.

On ISA serial the host waits for the agent's NUL announcement before sending
its hello, so console text on COM1 does not trigger a reply during serial
mouse detection. The C agent announces on its first idle pass and about once
a second while idle. For older agents that never announce, a machine expected
to have an agent retains a limited number of timed fallback hellos after
the boot delay. Readiness still requires a successful protocol handshake.

**macOS.** An Intel macOS guest (11 and later; Tahoe is what is exercised) runs the same Rust `vmlab-agent`, cross-built for `x86_64-apple-darwin` by cargo-zigbuild against zig's libSystem stubs — no Apple SDK — and ad-hoc signed with `rcodesign`; it is the bundle's `agent/macos-x86_64/vmlab-agent`. The channel is the same virtio-serial port, which macOS's AppleVirtIO console exposes as `/dev/cu.vmlab.agent.0`, a tty the agent takes raw. It handshakes as `os = "macos"` and advertises `terminal`, `exec`, `fileops`, `tail`, `metrics`, `set_time` and `clipboard`; it does **not** advertise `watch` (no recursive backend; FSEvents would bring a framework into a binary that links only libSystem), `tree` (no subreaper: an orphan goes to launchd, where nothing can count it), or any shared-app mode, so the workspace syncer, process trees and `vmlab app` refuse by name rather than fail late. Metrics come from the Mach host (CPU ticks; "used" memory as Activity Monitor counts it: app, wired and compressed) and `getmntinfo` (`/` and the Data volume; the other system volumes are `nobrowse` and left out); `os_info` from `SystemVersion.plist`; the clock is stepped with `settimeofday`; shutdown and reboot go through `shutdown(8)`, where a halt is a power-down, because a Mac has no other. The clipboard is the **console user's pasteboard**, reached by running `pbcopy`/`pbpaste` inside that user's launchd session as that user; while nobody is logged in at the console there is no pasteboard, and both directions say so. The agent runs as root from a LaunchDaemon, `dev.vmlab.agent` (`/Library/LaunchDaemons/dev.vmlab.agent.plist`: `RunAtLoad`, `KeepAlive`, `/etc/paths`' `PATH`, stderr to `/var/log/vmlab-agent.log`); the binary is `/Library/vmlab/vmlab-agent`, and a repair replaces it and restarts the job with `launchctl kickstart -k system/dev.vmlab.agent` — a restart launchd owns, since a job's processes die with it. **Installation is offline, from Recovery**, because no unattended hook runs on a fresh macOS: the bootstrap ISO's `macos/` holds the agent, `install.sh` and `firstboot.sh`, and the build types `/Volumes/VMLAB/macos/install.sh [--user NAME --password PW [--full-name TEXT]] [DATA-VOLUME]` into the Recovery Terminal. It writes the agent, its LaunchDaemon and `.AppleSetupDone` (removing a stale `.AppleSetupTermsOfService`, which brings Setup Assistant's Terms page back by itself) onto the new system's Data volume. With `--user` it also arms a one-shot LaunchDaemon that on first boot creates that account as an administrator with `sysadminctl`, marks its per-user setup screens seen, and deletes itself and the root-only file holding the password. The account is an argument, not a file on the ISO, because the build types the command anyway and the ISO stays identical for every template — no password enters vmlab's content-addressed media cache.

§19 adds two capabilities to the agent, advertised as feature strings —
`fileops` and `watch` (§19.4) — and **retires the whole-file,
path-addressed transfer** above onto `fileops`, keeping its guest-computed
digest verification (§19.5). The protocol version is unchanged.

### 7.5 Shared folders

A VM may declare shared folders mapping a host directory to a guest path:

```
vm "dev01" {
  ...
  share { host = "./src"      guest = "/mnt/src" }
  share { host = "~/datasets" guest = "D:\\data"  readonly = true }
}
```

**Mechanism: two transports behind one `share {}` surface.** Each share carries `transport = "auto" | "virtiofs" | "smb"` (default `auto`).

**virtiofs** is the fast path: one `virtiofsd` per share, attached as a vhost-user-fs device, mounted natively by the guest (`mount -t virtiofs <tag>`). The original objection — virtio-fs carries FUSE session state outside QEMU, which historically made VMs unmigratable and blocked savevm-style online snapshots — expired with the QEMU ≥8.2 / virtiofsd ≥1.11.0 device-state transfer: vmlab runs virtiofsd with `--migration-mode=find-paths --migration-verify-handles`, so its session state (open handles included) rides the snapshot's migration stream. Validated: save under dirty FUSE state, online reload, and restore-much-later into a fresh QEMU + virtiofsd. Distributions ship older virtiofsd releases (Ubuntu 24.04 has 1.10.0), so vmlab reads the binary's `--help` once per binary and passes only the flags it lists: without `--migration-mode` (before 1.11.0) the share still works and online snapshots of that machine refuse (§7.3); without `--readonly` (before 1.13.0) an `auto` read-only share falls back to SMB and an explicit `virtiofs` one fails validation. A binary lacking the basic flags (QEMU's retired C virtiofsd) fails validation for any explicit `virtiofs` share. Costs accepted: the VM's RAM moves to a shared `memory-backend-memfd` (pre-existing snapshots of that VM stop restoring — the RAM block is renamed), one daemon per share, and the guest needs a virtiofs client (profile capability flag `virtiofs`; Linux ≥5.4 kernels have it, Windows needs the virtio-win driver + WinFsp in the template).

**virtiofs into a Windows guest is not trusted with large files.** virtio-win 0.1.302's VioFS driver (with WinFsp) fails large reads at random with `Error performing inpage operation`, and `robocopy /J` reports success for a copy that cannot be read back. The fault is in the guest driver: its zero-copy read path locks a read's buffer from whatever process context drains its request queue, so under concurrent reads the read fails before it reaches `virtiofsd` (virtio-win/kvm-guest-drivers-windows #1659, unmerged fix #1633). No `virtiofsd` flag or device setting avoids it, and VioFS 0.1.285, which predates that read path, copies correctly (#137). vmlab cannot see which driver a template carries, so the shipped Windows profiles leave the `virtiofs` capability off and `auto` shares on Windows ride SMB. A share that rides virtiofs into a Windows guest anyway, through an explicit `transport = "virtiofs"` or a profile override, is served as declared and `up` warns about it.

**SMB, served by the daemon at the segment gateway**, remains the universal fallback and the `auto` choice whenever host or guest lacks virtiofs support. Each SMB share is exposed as `\\<gateway>\<share>` on the VM's segment:

- **No guest driver burden.** Windows speaks SMB natively — nothing extra in template builds. Linux needs only kernel CIFS, which is ubiquitous, and uses `cifs-utils` when present.
- **`windows-legacy` works** instead of being excluded — SMB2 covers Windows 7/2008R2-era guests, and **SMB1 (NT1/CIFS) is supported for guests that predate SMB2** (XP/2003-era). Setting `smb1 = true` allows that share to accept SMB1 and permits NTLMv1 only on NT1 sessions. LM-only clients cannot authenticate because the generated 24-character password has no LM hash. SMB1 is off by default and conflicts with `transport = "virtiofs"`.
- Signing is mandatory for every SMB session on a machine, including NT1 sessions, unless all its SMB shares set `smb1 = true`. Only then is signing optional.
- **Zero device state in the snapshot** — pure network traffic; a restored VM's SMB sessions are stale TCP that the guest's SMB client transparently re-establishes; mounts persist.

Share contents are outside snapshot scope on both transports (§7.3).

**SMB paths and filenames.** For `auto` and `smb` shares and host-backed container volumes, the resolved host path must have no leading or trailing whitespace and must not end in a backslash. Samba trims whitespace and treats a final backslash as line continuation. Inside the share, Samba supplies short aliases for Windows-incompatible names such as `bad:name` and `dot.` and uses automatic case handling. A case-insensitive lookup can select either of two files whose names differ only in case.

**Host edits and SMB metadata.** On both writable and read-only exports, `smbd` grants no oplocks or SMB2 leases because host writes bypass the server. It disables Windows ACL mapping, extended attribute access and storage of DOS attributes in host extended attributes or mode bits. Writable shares still allow file replacement and timestamp changes. Replacing a file can change its permissions.

**Access model.** vmlab generates one SMB credential per machine automatically; a share is mappable only with its owning VM's credential, scoping shares to their declaring VM even on a shared segment. Under strategy 2 an unprivileged passdb holds one account, the host account for the daemon's effective UID, so each sharing machine gets an `smbd` of its own: its own password (`.vmlab/smb/machines/<machine>/creds`), its own host port and its shares alone, with the gateway sending port 445 from that machine's NIC to it. If that UID cannot be resolved to a Unix account, SMB startup fails. The servers answer no RPC pipe (`rpc start on demand helpers = no`), because an unprivileged `smbd` grants every session administrator rights there and a guest could set the account's password; the share list (`net view`) goes with it. Authenticated NTLMv2 + SMB signing is the baseline — required anyway because current Windows hardening (guest-auth blocking, signing requirements on recent Windows 11) rejects unauthenticated shares. None of this is user-visible: credentials are plumbed by vmlab.

vmlab writes a new credential to a private `.creds.tmp` beside `creds` and renames it into place. Under the machine's SMB directory lock, each credential load first removes any `.creds.tmp` left by an interrupted write.

**A share stays clear of the lab's state.** A share's host directory, and a container volume's host directory, may not hold the lab's state directory (`.vmlab`) or lie inside it, on either transport: `share { host = "." }` in a lab root is a validation error, and so is a share of a parent of the lab or of `~` when the lab is under it. The state directory holds the SMB server's own configuration, which `smbd` reads again when it changes, and every machine's disks, so a guest that reached it would not be confined to the declared directory (§2). The SMB server refuses to start with such a share however the configuration was built. Named volumes, which vmlab places under the state directory itself, are not affected.

**Unix extensions.** vmlab disables SMB1 and SMB3 Unix extensions on every SMB server, including when a guest opens its own session or a share enables `smb1`.

**Execute.** A guest may execute any file it can read on an SMB share, read-only shares included, whatever the host file's unix mode: Samba derives the NT ACL it reports from the mode bits, so without `acl allow execute always` a host file lacking an execute bit refuses a Windows guest's `CreateProcess` ("Access is denied") while reads and copies succeed. Execute grants nothing a read cannot already reach, and a read-only share stays read-only.

**Windows sessions (§19.2).** Drive letters and folder links are visible
across sessions, but each logon must authenticate separately. The Windows
agent receives the password over stdin, removes the old public desktop
script and Run value, and stores the machine credential in SYSTEM's
Credential Manager on that guest. Both the gateway entry and SYSTEM's
private copy for new logons survive a reboot without another `up`. The
agent connects existing desktops and new interactive logons, including
both tokens of a UAC split logon. It connects each developer logon before
spawning anything in it.

Modern Windows SMB mounts require an agent supporting `--smb-credential`.
If an older agent remains installed (for example with `agent_update = false`),
credential setup fails and all SMB mappings on that machine stop after the
retry window. Update the agent and run `up` again.

**Guest mounting** is performed through the guest agent once the VM is ready, which for a VM carrying a first-boot script (§6.1) is once that script has finished, since the script may run for half an hour and reboot the guest:

- **Linux (virtiofs):** `mount -t virtiofs <tag> <guest_path>` — no credential, no network dependency.
- **Linux (SMB):** `mount.cifs //<gateway>/<share> <guest_path>` with the password on a private descriptor (`PASSWD_FD`) when the guest has `cifs-utils`. Without it the agent mounts the share itself through mount(2) (`vmlab-agent --smb-mount`), the password reaching it on stdin, because busybox and util-linux `mount` take a password only on the argv. A guest with neither refuses the mount at once, naming `cifs-utils`.
- **macOS (SMB):** `/sbin/mount_smbfs //<user>@<gateway>/<share> <guest_path>` (`-o rdonly` for a read-only share) with `/usr/bin/expect` answering the password prompt on a private terminal. macOS has no virtiofs client, so a virtiofs share on it is reported unmountable (§5.3).
- On Linux and macOS the guest path is created (`mkdir -p`) before any mount. A mount that still fails once its retries run out is reported as a `share.unmountable` event naming the share and the error.
- **Retries.** Each mount step is retried on a capped backoff, 1 second doubling to at most 10, for five minutes from its first attempt: Windows' SMB client takes three to four minutes after boot to start. On Windows the first step of every share waits for that client, the Workstation service (`LanmanWorkstation`), to run, because until it does `net use` answers system error 67, which is also what a share name the server does not know answers; a disabled service is refused at once by name. The mapping's own five minutes therefore start once the client can map at all. An attempt starts only within the five minutes, and its exec is cut to the time left, at most 30 seconds, so a step gives up at most five minutes plus one exec timeout after it began. A refusal the step names (`refused_exit`) stops it at once. The window is a constant, not a setting.
- **A machine's provisions and playbooks wait for its mounts.** A step may read a share, so `up` waits for that machine's mounts to finish and prints its mount report before provisioning. A failed SMB mount on a modern Windows guest fails the wait and stops provisioning for that machine.
- **`up` reports the mounts before it reports the lab up.** For the machines no step waited on, once everything else is done it waits, at most 30 seconds, for each machine's mount steps to finish, then prints a `WARNING:` line naming the machine, the share and the reason for every share that will not mount, and for every share still failing when the wait runs out, with its attempt count, how long it has been retried out of the five minutes, and its last error; that share keeps retrying and its `share.unmountable` event follows if it gives up. A share whose guest is not ready yet gets a plain line saying it is still mounting. A share mounting without a fault when the 30 seconds run out, its step in flight and not yet failed, or failing only because Windows' SMB client has not started (system error 67 included), is waited for past them: `up` says it is waiting and returns once that machine's mount steps end, with the share mounted or named in a `WARNING:` line with its reason, so a first boot whose SMB client starts late never leaves a share missing with no word (#2300). Error 53, an unreachable gateway, is a fault and is still a warning at the 30 seconds. An unmountable share does not fail `up`: the machines are up and the rest of the lab works, as with a forward that cannot be installed, so the exit status stays 0.
- **Windows:** the agent stores the generated gateway credential in SYSTEM's Credential Manager before mapping the share, under the user name `<gateway>\<user>`: with a bare user name SYSTEM cannot use the entry, and `net use` fails with system error 1223. A drive-letter `guest` target maps directly. A folder-path target uses `mklink /D` to create a directory symbolic link to the UNC path. On every `up`, vmlab keeps a link pointing at the current gateway's share and replaces a link to the same share through another gateway. It verifies SMB access by opening a directory enumeration through the link, including for an empty share. Anything else at the path is preserved and the mount is refused with a `share.unmountable` event naming the path. A drive-letter mapping is deleted and mapped again on every `up` so it follows a gateway change.

**Server implementation.** No mature embeddable SMB *server* library exists in the Rust ecosystem (clients only, verified at time of writing), so this is the largest single engineering component the feature implies. Two permitted strategies behind the identical WCL/user surface:

1. **Embedded minimal SMB server in the daemon** — the design goal: SMB2 (negotiate/session(NTLMv2)/tree/create/read/write/query-directory/close + signing) plus the **SMB1/NT1 dialect for `smb1` shares** — a second, older protocol surface (different framing, NTLMv1 auth) that materially enlarges this component; no oplocks, no DFS. Self-contained, no dependencies.
2. **Bundled `smbd` as an interim backend** — the daemon generates config, runs Samba unprivileged on a localhost high port, and the switch proxies the segment gateway's port 445 to it. On startup and recovery the daemon searches for free loopback ports from 14450 through 65535, then from 1025 through 14449. Samba still ships an SMB1 server behind explicit configuration (`server min protocol`), so this backend covers `smb1` shares from day one. Cost: a Samba dependency (a documented host package) — **⚠ verify at implementation** that the bundled/target Samba build retains NT1 support, since distros increasingly trim it.

For strategy 2, the daemon verifies through Linux procfs that the foreground `smbd` child holds the TCP listener on the selected `127.0.0.1` port before reporting readiness. `smbd` binds with `SO_REUSEPORT`, so two servers of one user can listen on one port and each get part of the logons of the other; the daemon therefore reserves the port with a listener of its own while `smbd` starts, and a port that another server holds or reserves fails that port attempt. If verification fails or the listener is still missing after ten seconds, the daemon stops and reaps the child and fails that port attempt.

The PRD permits shipping 2 first and replacing with 1 later — including a hybrid where the embedded server handles SMB2 shares and `smb1` shares route to smbd; the user surface must not change between strategies.

**XP-era mounts.** The `windows-xp` and `windows-legacy` profiles require a free drive letter (`X:` or `X:\`) for each SMB share. Validation rejects folder targets. XP/2003-era guests carry the legacy agent over COM1 (§7.4), which runs `net use X: \\<gateway>\<share> /user:...` through `exec`. DOS guests have no SMB client worth automating, and stay screen-driven for whatever their template does with the network.

**Constraints, stated plainly:**

- Share *contents* are host state, outside snapshot scope — restore never rolls back files. The docs must say this loudly.
- A VM's shares are reachable only via a segment its NIC sits on; a VM with no NICs cannot have shares (validation error) — consistent with air-gapped-by-default.
- Port-isolated NICs (§9.1) can still reach the gateway, so shares work on isolated ports by design.
- The segment needs no `nat`: gateway:445 reaches the lab's `smbd` on a segment without egress, which gains that and nothing else.

---

## 8. Events, handlers, logging

### 8.1 Events

The daemon emits structured events, minimally:

- **Lifecycle:** `vm.starting`, `vm.ready`, `vm.stopped` (with reason: requested / guest-initiated / crashed), `vm.crashed`, `vm.suspended` and `vm.woken` (the guest slept and woke, §7.2; `vm.woken` carries a `cause`: `prevent_sleep`, `start`, `stop`, `restore` or `guest`), `lab.up`, `lab.down`, `snapshot.created`, `snapshot.restored` (an online restore's carries the clock outcome, `clock`, §7.3), `machine.clock_drift` and `machine.clock_unchecked` (§7.3), `template.built`, `usb.attached` and `usb.detached` (§5.2.1)
- **Errors:** QMP failures, QEMU process death, agent timeouts, network fabric errors, `lab.daemon_crashed` (emitted by the supervisor) — any unrecoverable error is an event before it is a failure.
- **Resource watchdog:** `host.disk_low` (configurable threshold on the filesystems holding `.vmlab/` and the template store — linked clones grow), plus headroom checks before snapshot operations.

### 8.2 Handlers

`on "<event>" run "<script.jrh>"` in the lab file binds events to Jarrah handler scripts, which receive the event payload and a lab handle. Handler failures are logged, never fatal to the daemon. Typical uses: collect artefacts on crash, alert on disk pressure, restart policies implemented in script rather than baked into the daemon.

Handler delivery is best effort. Each lab runs up to eight handlers concurrently. The daemon skips excess runs and repeated matches for the same script, event name and machine while a run is active or in the backlog at its completion. It warns on skipped runs and reports the number of events lost to receiver lag. Handler logs and provisioning output join partial writes per run, split lines longer than 16 KiB at UTF-8 boundaries and flush the last fragment on completion.

When the lab daemon begins cancelling background tasks during shutdown, it stops accepting new handler runs. Handlers already admitted share the daemon's bounded shutdown grace period.

Lab daemons emit their own events and forward them to the supervisor, which maintains the host-wide aggregate stream; subscribers can attach at either level.

### 8.3 Logging

Everything is logged: daemon log, per-lab log, per-VM log (QEMU stdout/stderr, QMP traffic at debug level, agent operations, network rule changes), all as **JSON lines** under `~/.local/state/vmlab/`. `vmlab logs [lab/]vm` tails or dumps; provision script output is captured into the lab log and streamed live to the invoking CLI.

---

## 9. Networking

The daemon contains a complete userspace network stack. This is vmlab's defining feature and the section with the most novel implementation surface.

The daemon's IPv4 parser rejects packets with an invalid header checksum. The checksum covers the entire header, including any options. Layer 2 switching between guests is unchanged.

### 9.1 The switch

Each segment is a virtual L2 switch inside its owning daemon (lab daemon for lab-scoped segments, supervisor for global ones — §3). Every VM NIC connects via a QEMU **stream-socket netdev** over a unix socket in `$XDG_RUNTIME_DIR/vmlab/`; the owning daemon does MAC-learning frame forwarding between ports of the same segment. Consequences, all deliberate:

- **No privileges required.** The userspace path needs no tap or capabilities, including on WSL 2. The optional kernel path uses the helper (§9.1.1), which assigns each tap to the requesting uid and checks ownership and queues before use.
- If the daemon temporarily runs out of file descriptors or otherwise fails to accept a NIC connection, it waits 100 ms and retries on the same Unix socket until it succeeds or the listener is stopped.
- The daemon sees every frame, which is what makes DHCP, DNS, routing, filtering, and redirection (below) implementable as switch participants rather than external services.
- **Port isolation:** any NIC may set `isolated = true`. The switch then drops guest-to-guest frames for that port (the private-VLAN model) — the NIC can reach the daemon's gateway services (DHCP/DNS), the segment's NAT port, port-forwards, and daemon routing, but never neighbouring guests. Works on any segment, built-in or declared. On a global segment (§9.2) that covers the guests of every other lab and host on it: the NIC reaches the segment's shared gateway behind the trunk, and no guest there.
- Throughput is a stated non-goal (§1.2). The netdev attachment is designed so a vhost-user or tap backend can be substituted per segment later without changing lab semantics.

#### 9.1.1 Kernel fast paths (implemented optimisation)

The substitution seam above is exercised by two opt-in eBPF fast-path tiers, selected empirically at daemon startup and surfaced by `vmlab fastpath` (and a badge in the web UI):

- **afxdp** — VM NICs attach as TAP devices, inherited by QEMU or passed to vmlab-hv over its control socket, with a per-segment XDP program forwarding known non-isolated guest unicast tap-to-tap in-kernel. Broadcast, gateway-addressed, unknown, and isolated traffic punts to the daemon over a tagged host tap and traverses the userspace switch as before.
  The helper keeps each TAP down until it attaches XDP, installs a blackhole root qdisc to discard host stack transmissions and suppresses IPv6 link-local address generation. Failure at any step closes the queues without handing them to the daemon. Each TAP belongs to the account that started the helper, so that one member of a machine-wide install cannot open a TAP of another, and the helper gives up a TAP that has a queue it did not open.
  On release the helper clears every devmap slot still pointing to the TAP before closing its queue, even if the hypervisor keeps the TAP open. The daemon reuses the tag only after the helper confirms release.
- **sockmap** — the stream-socket attachment is kept, but sk_skb programs splice known guest-to-guest unicast between the QEMU sockets in-kernel; everything else passes to the daemon's readers unchanged. Functionally validated but *measured slower* than the userspace fabric (af_unix redirects ride the kernel's psock backlog workqueue), so `auto` never selects it — it exists for explicit evaluation via `fastpath = "sockmap"`.
- **userspace** — the fabric exactly as specified above; always the fallback.

The rootless guarantee is untouched: both kernel tiers need CAP_BPF + CAP_NET_ADMIN, and each daemon *proves* a tier works on its host (loading the programs and pushing frames through throwaway taps/sockets) before using it — a daemon without a privileged helper, or on WSL2, degrades to `userspace` silently. The daemons never hold those capabilities: every privileged step (creating a tap, loading and attaching vmlab's embedded BPF objects, writing their maps) is a request to `vmlab-fastpath`, a helper installed beside `vmlab` that each daemon starts on a socket of its own and that exits with it. A tap keeps its XDP program until the tap itself is destroyed: the program is attached to the device, not held by the helper, so a tap that outlives the helper or the daemon in a hypervisor's descriptor still passes no guest frame to the host's network stack. Its request vocabulary is closed — those steps and nothing else; a devmap slot may only point at a tap the helper created, MACs must be unicast, passed descriptors must be the unix sockets the sockmap tier expects — and it refuses anything else. In an install for the whole machine `install.sh` grants the helper, and only the helper, those two capabilities without a question, and its group is `vmlab` with mode 0750. In an install per user from a terminal, `install.sh` asks whether to grant the helper, and only the helper, those two capabilities as file capabilities (`sudo setcap cap_bpf,cap_net_admin+ep`), defaulting to no; `--fastpath`/`--no-fastpath` decide without asking, and with no terminal it prints the command. It offers nothing to root, on WSL2, or on a `nosuid` mount. There `install.sh` sets mode 0755 on `vmlab` and 0700 on `vmlab-fastpath` regardless of umask. The `vmlab` binary itself has no file capabilities. Lab semantics are tier-invariant by construction: only frames the daemon provably doesn't need to see (known unicast between two non-isolated guest ports of one segment) are ever forwarded in-kernel; the gateway MAC and service/trunk ports never enter the kernel forwarding tables. Selection can be forced with the `fastpath` host-config field (`auto`/`off`/`sockmap`/`afxdp`) or `VMLAB_FASTPATH`.

### 9.2 Segments and namespacing

- Segments are **lab-scoped by default**: `corp` in lab A and `corp` in lab B are different wires.
- A segment declared `global = true` (or addressed by a namespaced name, e.g. `shared/backbone` — exact scheme per WCL conventions) is owned by the **supervisor**, created on first attach, destroyed on last detach, and shared by every lab that attaches to that name. Lab daemons attach via segment trunks (§3.1); the supervisor runs the shared segment's DHCP/DNS so registrations span labs coherently. Cross-lab VMs on a shared segment get mutual DNS registration (§9.6). The shared DHCP honours each attached lab's static `ip`s as reservations (§9.4) while that lab stays attached, and serves the segment's `mtu`; a static address it cannot reserve (outside the subnet, the gateway's, or another lab's reservation or lease) falls back to a dynamic lease, and the **first lab to attach sets the segment's MTU** for its life — a lab declaring a different one still joins. Both refusals are warnings on that lab's `up`, never a failed attach.
- **Cross-host attach:** a segment may declare a remote peer (`connect { host = "helios:port" }`); the two **supervisors** bridge the segment by tunnelling L2 frames over the same trunk protocol used locally (§3.1), over TCP. This is the entire cross-host story for v1 — VMs stay local, wires can span hosts. Supervisor-to-supervisor links authenticate with a **pre-shared key** configured on both hosts — deliberately simple; no certificate machinery in v1. The handshake gives whatever the dialer reaches an HMAC under the key, so the key must survive offline guessing: the host config refuses a `psk` shorter than 32 characters, and each handshake checks it again.
  The supervisor that establishes the trunk by dialing supplies the subnet and runs the gateway, DHCP and DNS for both sides. Any labs on the accepting side use that DHCP server for dynamic leases. Their DNS registrations, static reservations and MTU declarations are local configuration that the trunk does not carry. With reciprocal `connect` declarations, the first successful dial decides which side serves the segment. Both peers need the same trunk protocol version.
  Each supervisor accepts up to 32 simultaneous inbound trunks across all peers. Disconnecting frees a slot. The accepting supervisor refuses subnets outside /1 through /30 and any claim that would consume the last free /24 in its automatic global pool (`10.214.0.0/16`).

### 9.3 Multi-lab concurrency

Multiple labs run simultaneously. VM names are scoped per lab; the CLI addresses `vmlab <cmd> <vm>` using the cwd's lab context, or `lab/vm` explicitly from anywhere.

### 9.4 DHCP

**On by default for every segment.**

- Subnets auto-allocate as /24s carved from a host-wide pool — default **10.213.0.0/16**, overridable in host-level daemon config — when not declared. Declared subnets are honoured.
- The daemon serves leases at the segment gateway. VM NICs with a static `ip` become **DHCP reservations** keyed on the NIC's persisted MAC — guests keep plain DHCP config and still land on deterministic addresses. Static IPs may sit outside the dynamic pool.
- DHCP options served: gateway, DNS server (the daemon by default — overridable per segment to e.g. a DC, or suppressible), domain suffix, and **classless static routes (option 121)** from the segment's `routes {}` declarations and its daemon-routed peers (§9.6), with the default route alongside them (a client given option 121 ignores option 3).
- Per-segment opt-out: `dhcp = false` for segments where a lab VM (DC, pfSense, dnsmasq experiment) should own addressing.

### 9.5 DNS

**On by default**, answering on each segment's gateway address.

- **Auto-registration:** every guest NIC registers as `<vm>.<lab>.<suffix>` (and a short `<vm>.<suffix>` alias where unambiguous within the segment). Suffix configurable; default **`vmlab.internal`** (avoiding `.local`/mDNS collisions).
- **Static entries:** arbitrary name→IP records declared per segment or per lab, wildcards supported.
- **Forwarding:** the segment DNS server returns authoritative NXDOMAIN for unknown names at or below the configured suffix. It forwards unresolved queries outside that suffix to a configurable upstream, defaulting to the host's resolver.
- Global segments resolve names across all attached labs.
- Per-segment override of the DNS server handed out via DHCP, or full opt-out — AD labs need the DC to own DNS.

### 9.6 Routing

Two distinct mechanisms, both in v1:

1. **Guest routes via DHCP option 121** — segment-declared `routes {}` are pushed to every guest at lease time. The mechanism for multi-segment topologies routed through a **VM** (firewall/router labs).
2. **Daemon inter-segment routing** — the daemon itself forwards L3 between two segments. **Explicit opt-in per segment pair, never default**; segments are isolated unless connected by declaration or by a router VM. Declared in WCL (`segment { routes_to = [...] }`) and toggleable at runtime from scripts (`seg.route_to()` / `seg.unroute_to()`, §10.2).
   - **Bidirectional.** A pair is unordered: `routes_to = ["b"]` on `a` connects `a` and `b` both ways, and declaring it on either side or both is the same thing.
   - **Guests learn it by DHCP.** Each segment of a pair pushes the other's subnet via its own gateway in option 121, beside the default route. A runtime change reaches leases granted after it; renewals are not forced. Guests with addresses configured inside the guest (not DHCP reservations) add the route themselves.
   - **No NAT.** Routed traffic keeps its source addresses; NAT (§9.7) is for internet egress only.
   - **Source addresses.** Before forwarding or answering traffic for a connected segment, the daemon silently drops packets whose source is outside the incoming subnet or is its network, broadcast or daemon gateway address.
   - **ARP resolution.** Each outgoing gateway queues up to 16 packets per unresolved next hop for up to 256 next hops. At capacity, a new destination replaces the oldest unresolved entry and gets an ARP request immediately.
   - **L3 rules apply** (§9.9): `block`/`redirect` rules are enforced on routed traffic at the switch ingress of the segment it is leaving; the segment it enters un-DNATs replies to its own redirects.
   - **Lab-local only.** `routes_to` naming a `global` segment, or declared on one, is refused at validate by name, as is a segment naming itself.
   - Routing runs in the daemon's userspace fabric: a packet for a connected peer arrives at the gateway MAC (which every fast-path tier punts to userspace), leaves the peer's gateway toward the ARP-resolved destination with its TTL decremented, and is never fragmented — an oversized packet with DF set is answered with ICMP fragmentation-needed.

### 9.7 NAT / internet egress

Internet egress is provided by a **slirp/passt-style userspace NAT attached as a port on a switch** — outbound TCP/UDP/ICMP from guests translated to host sockets, no privileges required. Two ways to get it:

- **Declared segments:** `nat = true` on the segment. Off by default — declared segments are isolated unless you say otherwise.
- **The built-in `nat` segment:** `nic { nat = true }` attaches the NIC to a per-lab, daemon-provided NAT segment — DHCP, DNS, and egress on, nothing to declare. It is a shared segment within the lab, so VMs using the shorthand can reach each other by default. Adding `isolated = true` to the nic (port isolation, §9.1) keeps the zero-declaration egress while cutting the NIC off from neighbouring guests.

Combined with the no-NIC default (§5.2), the connectivity ladder is: nothing → `nat = true` shorthand → declared segments.

**The host's loopback is not part of egress.** A flow leaves the NAT as a connection from the host itself, so the NAT refuses every new flow to `127.0.0.0/8` and `0.0.0.0/8`: a TCP connect gets a RST, UDP and ICMP are dropped. A service bound to loopback stays reachable from the host only. Two things on loopback remain reachable, both put there by the lab: its own host services (each `smbd` TCP port only for the source MAC assigned to its gateway:445 redirect, even if another rule targets that port) and the target of a `redirect {}` (§9.9) the lab declares onto a loopback address, in the protocol and at the port the rule names. The host's interface addresses stay reachable, which is how a guest reaches a host-side service. Worktree isolation (§21.4) refuses those too.

The userspace TCP engine treats a zero maximum segment size (MSS) in a guest SYN or SYN-ACK as an omitted option. It uses the segment's MTU to size outgoing data in that case.

### 9.8 Port forwarding

Declared in WCL (`forward { host_port = 13389 to = "dc01:3389" }`) or created at runtime via CLI/script. The daemon listens on the host address and proxies TCP and UDP into the segment. This is the host→guest access path (RDP, SSH, web UIs) and works identically under WSL2 (where Windows-side access then rides WSL's own localhost forwarding). A forward listens on every host interface (`0.0.0.0`) unless it declares `bind`, an IPv4 address the host owns (`forward { bind = "127.0.0.1" host_port = 8443 to = "web:443" }`, and the same field on a container `port {}`); validation refuses anything that is not an IPv4 address literal, and installing the forward fails, naming the address, when the host has no such address. `127.0.0.1` keeps a forward to a service that trusts its caller off the LAN, and Windows on WSL2 still reaches it through localhost forwarding. Under worktree isolation (§21.4) every forward binds `127.0.0.1` whatever it declares, and `up` warns about a `bind` that isolation overrides. A frozen family's port slots (§21.7) test whether a port is free on the address the forward binds.

A TCP forward holds at most 128 connections at once, and the TCP forwards of one segment together at most 256: each is a descriptor and a task of the lab daemon, opened by whoever reaches the listener. A connection past the limit is accepted and closed at once, and the lab daemon's log says so once per run of refusals.

The daemon waits up to ten seconds for a guest to answer a TCP forward's handshake. It retries the SYN five times at one-second intervals and accepts a reply until the deadline.

A UDP forward tracks up to 128 peers, with at most 32 per source IP. Each source IP and port pair holds one gateway port until 60 seconds pass without traffic in either direction. The listener drops datagrams from new peers beyond either limit. If a peer's queue fills, the listener drops further datagrams from that peer until space opens and continues serving other peers. After a receive error the listener waits 100 ms before retrying and warns only on the first consecutive failure.

`host_port` may be omitted (`forward { to = "web:80" }`): the host port is then **automatic**. WCL has no int-or-string type, so leaving the field out is the only spelling. The lab daemon binds a free port (port 0) when it installs the forward and reports the port it got: `vmlab status` lists every installed forward in a `FORWARD HOST GUEST PROTO` table, marking an automatic port `(auto)`, `status --json` carries the same as the lab's `forwards` list (`machine`, `segment`, `host_port`, `guest`, `proto`, `auto`), and the `forward.installed` event names the bound port. A machine restart re-installs its forwards against the new lease, and an automatic one asks for the port it held first, falling back to a fresh one only when that port has been taken meanwhile; so the port is stable while that lab daemon runs, and may change after a full `vmlab down` (which ends the daemon) and `up`, or any other daemon restart. Duplicate detection (validation and the forward plan) applies to declared ports only. Two lab instances of one file (§3) use automatic ports; fixed ones collide.

### 9.9 Filtering and redirection

Two enforcement layers, declared in WCL and **mutable at runtime from Jarrah scripts** — runtime mutation is a first-class lab scenario ("block the DC, watch the client fail over"). Static filtering and redirection belong in `vmlab.wcl`; there is no `vmlab net` CLI surface:

- **DNS rules** (per segment or lab): sinkhole a name (NXDOMAIN or 0.0.0.0) or override it to a chosen IP. Wildcards supported (`*.telemetry.example.com`). Only effective for guests using the segment DNS.
- **L3 rules at the switch** (per segment): match on IP/CIDR and optionally protocol/port.
  - **block** — drop, answering with ICMP unreachable / TCP RST where feasible so guests fail fast.
  - **redirect** — DNAT: traffic to X[:port] rewritten to Y[:port], with the daemon maintaining the connection state to rewrite return traffic.

On a global segment (§9.2) a lab's sinkholes and block rules hold for that lab's own machines: another daemon serves the segment, so the lab daemon enforces them on its own switch, before the trunk. `record` and `redirect` have no effect there.

Evaluation order: redirect rules before block rules; within a layer, most-specific match wins; ties broken by declaration order. The full resolution algorithm must be specified precisely in the implementation design doc.

An IP fragment carries no port a rule can trust. A TCP or UDP fragment is dropped, with no reply, when a rule with a port covers its destination address and protocol; port-less rules match a fragment as any packet.

---

## 10. Jarrah scripting surface

> **⚠ Binding note.** Function names, signatures, module/import syntax, and the shape of `Value`/`Result` types below are illustrative. The real surface binds to the Jarrah spec; vmlab registers its API as a Jarrah host module and writes the corresponding `.jrhi` interface file with `vmlab jrhi` (the legacy `vmlab wscripti` still writes `vmlab.wscripti`) so script authors get full LSP support (diagnostics, hover, completion), mirroring the Config Weave approach.

Scripts are **daemon-unaware**: they receive a lab handle and operate on it. Provision scripts and event handlers use the same API.

### 10.1 Lab handle

```
lab.machine("api") -> Machine        # any machine, error if undefined
lab.machines() -> [Machine]
lab.vm("dc01") -> Machine            # error if undefined, or if it's a container
lab.vms() -> [Machine]               # the VMs only
lab.container("web") -> Machine      # error if undefined, or if it's a VM
lab.containers() -> [Machine]        # the containers only
lab.this_vm() -> Machine             # the machine that declared this script
lab.segment("corp") -> Segment
lab.usb_devices() -> [UsbDevice]     # host USB devices and who holds each (§5.2.1)
lab.name() -> string
lab.log(msg)                         # into the lab log + live CLI stream
```

There is one machine handle, not one per kind (ADR-0002). `lab.vm` and
`lab.container` remain because they read well and because rejecting the other
kind's name gives a better error than "no such machine" — but they return the
same `Machine`, and every operation below is available on all of them.
`Vm` remains a silent compatibility alias for `Machine` so first-boot scripts
embedded in older templates continue to compile; new scripts document and use
`Machine`.

### 10.2 Segment handle

```
seg.block(cidr)          seg.unblock(rule_id)
seg.block_port(cidr, proto, port)     # only tcp or udp, since ICMP has no ports
seg.redirect(from, to, opts)
seg.dns_set(name, ip)    seg.dns_sinkhole(pattern)   seg.dns_clear(...)
seg.route_to(other_segment)          # opt-in inter-segment routing, both ways (§9.6)
seg.unroute_to(other_segment)        # take the pair apart again
seg.forward(host_port, vm, guest_port) -> bound_host_port
seg.rules() -> [Rule]
```

`seg.forward` returns the TCP port the host actually bound. Pass `0` to let
the host choose a free port. A fixed port may shift under worktree isolation
(§21.7). The script forward resolves its guest address once at installation.

### 10.3 Machine handle

Every operation is available on every machine. What a particular machine cannot
do is reported **at call time and names the capability** — `screenshot` on a
machine with no display fails with *"machine `api` has no display"*, never with
"no such method" and never with a claim about its kind. That is what keeps the
expansion point open: the day a container reports a display, the same script
works unchanged.

**Lifecycle / state**

```
m.start()  m.stop()  m.stop_force()  m.restart()  m.poweroff()
m.name() -> string   m.kind() -> "vm" | "container"
m.state() -> Running | Stopped | ...
m.wait_ready(timeout)                # fully usable: agent up, first-boot done
m.is_ready() -> bool   m.is_healthy() -> bool   m.agent_answering() -> bool
m.boot_id() -> string                # same for one guest boot, new after any reboot
m.wait_rebooted(since, timeout)      # boot_id differs from `since`, then ready again
m.wait_shutdown(timeout)
m.ip() -> string   m.ip_nic(i) -> string     # from lease table / agent
m.logs(lines) -> string              # console log, where the machine keeps one
m.eject_cdrom()                      # install CD-ROM only; out until QEMU restarts
```

Once the daemon accepts `m.restart()`, cancelling the script ends its wait.
The daemon continues the restart, including any pending first boot. A later
stop or `down` can still prevent the machine from starting again.

Inside a machine's **own first-boot provision**, `is_ready` / `wait_ready` mean
agent-level readiness rather than full readiness: full readiness is unreachable
until that script returns, and a first-boot script that reboots its guest needs
to wait for it to come back. Everywhere else they mean full readiness.

`agent_answering` is a live ping, so it cannot see a reboot that finishes
between two probes: a fast guest answers the next one through the new boot's
agent. A script that asks its guest to reboot reads `boot_id` first and calls
`wait_rebooted` after. `boot_id` is read over the agent's `exec`, on every agent
tier: Linux's `/proc/sys/kernel/random/boot_id` (container micro-VMs included),
Windows' kernel boot counter (`BootId` under the prefetcher's registry key),
and macOS's `kern.bootsessionuuid` (`sysctl -n`).
If Windows' counter is missing or unreadable, `boot_id` fails and
`wait_rebooted` retries within its timeout. WMI's last boot time can change
when the clock is corrected, so it cannot establish a reboot.
Windows 9x/ME, DOS and TempleOS have no boot identity and say so.

**Snapshots**

```
m.snapshot(name)                    # online or offline per current state
m.restore(name)                     # resumes running iff snapshot was online
m.snapshots() -> [SnapshotInfo]     # name, taken_at, power_state
m.delete_snapshot(name)
```

**Input** — the Display capability

```
m.send_keys("ctrl-alt-del")         # chords, QMP sendkey naming
m.type_text(text)  m.type_text_paced(text, delay_ms)
m.mouse_move(x, y)  m.mouse_click(button)  m.mouse_drag(...)
m.mouse_click_match(match_result, button)
```

Paced typing treats negative delays as zero and rejects delays above 365 days before sending input.
Within a script run, all handles for the same machine share a click target. It starts at (0, 0)
and follows the last successful move or drag to its endpoint.

**Screen** — the Display capability

```
m.screenshot(path?) -> Image
m.wait_for_image(ref, opts) -> Match        # opts: timeout, threshold,
m.wait_for_any([refs], opts) -> Match       #   region{x,y,w,h}, interval
m.find_image(ref, opts) -> Match | None     # single-shot, no wait
m.ocr(opts) -> string                       # Tesseract; opts: region, scale,
                                            #   layout
m.wait_for_text(pattern, timeout_secs) -> TextMatch # regex pattern
m.wait_for_text_opts(pattern, timeout_secs, opts) -> TextMatch
m.record(path, opts) -> Recording           # console video (§11.1); opts: fps,
                                            #   size, compress_idle, timeline,
                                            #   max_duration; r.stop() -> path
```

OCR reads the frame (or the region) in greyscale, enlarged `scale` times (1–4, default 3) with a Lanczos3 filter and capped at 16.4 MP, because tesseract misreads console-sized fonts at their own size; `layout` picks tesseract's page segmentation: `block` (psm 6, the default), `sparse` (11), `line` (7) or `auto` (3).

OCR requires a region with positive width and height and an origin inside the frame. It clips the region to the frame before scaling. If Tesseract fails, the error includes its exit status and any diagnostic text from stderr.

Both text waits include capture and OCR in one timeout. Even the first OCR result must arrive before the deadline. A zero timeout skips capture for text waits and allows one check for `wait_for_image`.

Reference images are paths relative to the lab (convention: `images/` beside `vmlab.wcl`). Each image wait loads a reference on first use and reuses its decoded pixels until the call ends. Matching is normalised template matching with a finite similarity threshold from 0 to 1 inclusive (default 0.9). `Match` carries location + score, so a found image can anchor a relative mouse click. `TextMatch` carries only the matched text.

Screenshots, OCR, image matching and their waits use the native frame protocol for every vmlab-hv display, including virgl and Vulkan. They wait for guest output as described in §11.1. Ordinary pointer input uses current display dimensions without waiting for guest pixels. An image `Match` carries the full capture's `screen_width` and `screen_height`. `mouse_click_match` scales its centre against those dimensions even after a resize. Subsequent clicks reuse that position until another move or drag. The guest may have rearranged its controls.

**Guest agent**

```
m.exec(cmd, opts) -> ExecResult     # exit_code, stdout, stderr; timeout opt
m.copy_to(local, guest_path)
m.copy_from(guest_path, local)
m.logins() -> [Login]               # the machine's declared logins (§19.2)
```

`opts` on `exec` carries `user` (and `password`, for an account the lab file
never declared), the Jarrah rung of §19.2's precedence ladder. Reading the
declared logins is what lets a provision script create *exactly* the account
declared, rather than the password existing in two places that drift.

**Host USB** (§5.2.1) — VMs booted with `usb = true`

```
m.usb_attach(selector) -> UsbDevice        # <vid>:<pid>[@serial] | port:<path>
m.usb_attach_force(selector) -> UsbDevice  # also a HID keyboard or mouse, or a mounted disk
m.usb_detach(selector)   m.usb_detach_all()
m.usb_attached() -> [UsbDevice]
```

`UsbDevice` carries `id` (the `port:<path>` selector naming exactly that device), `vendor_id`, `product_id`, `serial`, `port`, `product`, `manufacturer` and `attached_to` (`lab/vm`, or none). `force` is its own verb because Jarrah has no optional arguments, and `usb_attach(sel, true)` would not say what the `true` overrides.

All blocking calls take timeouts and return Jarrah `Result`s; an error propagating out of a provision script fails the provision run (and therefore `vmlab up`) with the error attached to the lab log.

### 10.4 Execution model

- Each `Term.send` or `Term.send_line` has a 30-second deadline. A timeout closes the session because input may be partial. `Term.expect(pattern, 0)` checks buffered and queued output without waiting. Both `read` and `expect` defer an incomplete UTF-8 character until more bytes arrive or the session ends, replacing invalid sequences with U+FFFD.
- Cancellation interrupts a script waiting for a terminal to close or a recording to stop. The daemon finishes closing the session or finalising the recording independently.
- Provision scripts are declared inside the `vm {}`/`container {}` they belong to and run during `up` in declaration order, once that machine is ready, after the provisioning of every machine it names in `depends_on_provision` (§7.2), and in parallel with other machines' provisioning. A script orchestrating multiple machines (stand up DC → wait → join member) is the expected normal case — it reaches the others through the lab handle, and `lab.this_vm()` gives it the machine that declared it, VM or container alike.
- Any script is also invocable ad hoc: `vmlab script scripts/whatever.jrh` (no owning machine, so `this_vm()` is unavailable).
- Event handlers receive `(event: Value, lab)` — the one dynamic escape hatch, consistent with Config Weave's boundary model.
- Template build scripts get the same API scoped to the single build VM (a lab handle containing one VM).

---

## 11. Console access

The native viewer starts through `setsid` in its own session with all three standard streams connected to `/dev/null`. A VNC `host.viewer` template accepts shell-style quoting without running a shell. vmlab replaces `{}` inside each parsed argument with the socket path, or appends one `unix://<path>` argument when there is no placeholder. Only ports 5900–5999 map to display numbers for `gvncviewer` and `vncviewer`. If all are busy, `remote-viewer` and `--tcp` can still use an arbitrary free port.

Every VM gets a VNC display served on a unix socket (TCP optional, off by default). `vmlab console [lab/]vm` connects — launching a configured viewer, with a TCP-forward fallback for environments (WSL2) where the viewer lives on the Windows side. SPICE is explicitly deferred. VMs are headless by default in the sense that nothing attaches unless asked; the display always exists so screenshots and console attach work at any moment.

`gui = true` (per VM, or as a lab-wide default) is a convenience that auto-opens a viewer on `vmlab up` — and watches the build VM during `vmlab template build`. It is **never** QEMU's own GTK window: the VM always runs headless behind VNC, so the viewer is a separate client process and closing its window only disconnects (the VM keeps running; `vmlab console` reattaches). The viewer is launched from the interactive CLI, not the headless lab daemon.

For VNC, an explicit `viewer` in host config connects directly to the VNC unix socket. Otherwise vmlab uses the first of `remote-viewer` (virt-viewer), `gvncviewer`, and `vncviewer` found on `PATH` and bridges the socket to a localhost display port. Neither `vmlab console` nor the `gui = true` auto-open ties up the terminal: a TCP viewer's bridge runs in a detached helper (`vmlab __vncbridge`, in its own session) that exits when the viewer window closes. With no viewer at all, `vmlab console` falls back to bridging and printing the address to attach to manually (the WSL2 path, also forced with `--tcp`). A localhost port is open to every user of the host and `vnc.sock` asks its clients for nothing, so every bridge asks each TCP connection for a password of its own with VNC authentication (RFB security type 2) before it connects it to the socket: vmlab hands the password to the viewer it starts (a connection file for `remote-viewer`, a password file for `vncviewer`, both owner-only) and prints it for a viewer that asks or that the user starts. A close on either side of a bridged connection closes the other.

**Native viewer for vmlab-hv.** Machine status reports `hypervisor` as `qemu` or `vmlab`. For a vmlab-hv VM, `vmlab console` and `gui = true` on `up` and template builds prefer `vmlab-hv-viewer`, passing `--display <display.sock>` and `--machine <name>`. The binary comes from `host.vmlab_hv_viewer`, else beside the configured `host.vmlab_hv`, then in the running build's `../hv/bin`, then on `PATH`. A missing binary prints an installation notice and falls back to the VNC selection above. `host.viewer_release_chord` optionally supplies `--release-chord`; otherwise the viewer keeps its default left Ctrl+Alt. The viewer waits for the display socket, reconnects across guest reboots, and selects shared memory under WSLg itself. QEMU viewers are unchanged, and `--tcp` explicitly selects the VNC bridge on either hypervisor. Screenshots and recording keep their existing shared-memory consumers.

The native viewer draws with Vulkan. Under WSL it opens an X11 window, and when
Vulkan offers only a processor as its device, or fails at the start or later, it
draws over X11 with shared memory, where only changed areas are copied to the
window. Without an X server it keeps Vulkan. `--draw auto|vulkan|x11` of the
viewer, or `VMLAB_VIEWER_DRAW`, chooses by hand. `viewer.log` in the state
directory names the way and the reason for each console window.

Clicking the native viewer enables keyboard input until the release chord
or focus loss. If the desktop refuses capture, host shortcuts remain active
and the guest receives keys delivered to the focused window. The window title
says `keyboard grabbed` only while the desktop leaves its shortcuts to the
viewer. Under WSLg the viewer does not grab, because Windows takes its keys
first. The release chord with the right button opens a menu that sends
Ctrl+Alt+Delete, Alt+Tab, Alt+F4, the Windows key or Windows+Tab. After the
display is lost the title says `waiting for display`. When the viewer
cannot open a pidfd for the display server, it watches the socket alone and
allows five seconds after disconnect for a replacement server to connect.

Native clipboard sharing is off by default, including for `gui = true`.
Only `vmlab console --clipboard` passes the lab socket and enables two-way
text sharing for that window. Use `--clipboard=host-to-guest` or
`--clipboard=guest-to-host` for one direction. Sharing requires the native
viewer and pauses on focus loss. When sending, the viewer copies current
host text on focus gain and sends changes while focused. When receiving,
it takes the first guest sample after focus or a host write as a baseline
on a separate pass. Only subsequent changes replace host text.

**Audio.** A VM is silent unless it declares `audio = true`, because most labs are headless automation and a sound card in every guest is noise for nothing. With it, a VM on vmlab-hv (§22) gets an Intel HDA controller at 00:1b.0, which Windows and Linux drive with no guest driver installed, and vmlab-hv plays its PCM straight into the user's audio session from its own process: PipeWire where its socket is under `XDG_RUNTIME_DIR`, else the PulseAudio server `PULSE_SERVER` names (WSLg), which vmlab-hv inherits from the lab daemon. Each such VM is its own node, `vmlab.<lab>.<machine>`, described as `vmlab <lab>/<machine>`, so `wpctl` or pavucontrol sets its volume, mutes it or routes it like any application. `microphone = true` attaches the host's default source as the card's capture stream; without it no capture stream exists. A host with neither server plays into a null sink. macOS on the M1 (profile `macos-m1`) gets a USB sound device in place of the HDA, on the same kind of node, and no microphone (§22.9). An aarch64 VM gets a virtio-snd (§22.5); a Linux guest on x86 gets the HDA. QEMU VMs get no sound card, and `audio` or `microphone` on one is a validation error naming vmlab-hv. The console recorder (§11.1) records what the guest plays on vmlab-hv, whatever the host plays it into, the null sink included, and never the microphone.

### 11.1 Console recording

The lab daemon records a VM's console to a video file. It holds one long-lived, shared RFB connection of its own to the VM's existing VNC socket — beside `vmlab console` and the input transport, never through them — receives incremental framebuffer updates and QEMU's cursor shape, composites the pointer and a ripple at each click vmlab sends, and pipes constant-rate frames to host `ffmpeg`.

**Control.** `vmlab record start <vm> [-o path] [--fps N] [--size WxH] [--compress-idle[=secs]] [--timeline] [--max-duration D] [--no-audio]`, `vmlab record stop <vm>` (answers with the finalised path and the video's length) and `vmlab record status [vm]` (path, start time, elapsed time and options of each live recording; `vmlab status` shows the same per machine, in `-v` and `--json` too). `--record <vm>=<path>` (repeatable, with the same option flags applied to every recording named) on `vmlab script` records for exactly the run — finalised when the script returns, success or failure — and on `vmlab up`, `vmlab vm start` and `vmlab vm restart` records from the first frame: QEMU starts paused (`-S`), the recorder attaches, then the VM is continued over QMP. From Jarrah, `m.record(path, opts)` returns a `Recording` whose `stop()` finalises and returns the path; a recording a script never stops is finalised by the daemon when the run ends.

**Output.** The path's extension picks the format: `.mp4` (H.264, `yuv420p`) or `.webm` (VP9); anything else, `.gif` included, is refused before recording starts — convert afterwards. The CLI resolves a relative path against the caller's working directory and sends an absolute one; Jarrah resolves against the lab root; no path means `.vmlab/recordings/<vm>-<timestamp>.mp4`. Constant frame rate, 30 fps by default. One output size per file, 1920x1080 by default; every frame is scaled with its aspect preserved and letterboxed, so a recording that starts at a 640x480 boot screen and ends on a larger desktop is one file at one size.

The recorder passes the output path to ffmpeg unchanged. MP4 uses fragments with a keyframe at least once per second of video. After an abrupt interruption, completed fragments remain playable. Buffered frames and the unfinished fragment may be lost. An interruption before the first fragment completes can leave no playable video.

**Pointer and clicks.** QEMU never puts the pointer position on the wire, so the pointer is drawn at the last absolute position vmlab itself sent through the machine's display — `send_keys`, `type_text`, `mouse_move`, `mouse_click` and `mouse_drag`, from a script or the CLI, are the only input source the recorder knows; a human's input through a VNC viewer is not tracked. The pointer is drawn only once a cursor shape rectangle has arrived (virtio-vga and virtio-gpu, qxl, vmware); std VGA, bochs and cirrus guests paint their own pointer into the framebuffer and send none, so nothing is drawn twice. A `DesktopSize` change, a reconnect or a guest reboot resets the shape to unknown until a new one arrives — and QEMU's re-announcement of the shape it already sent (the same pixels with the hotspot zeroed, which it emits at a virtio-gpu reset and beside every `DesktopSize` through a reboot) does not count as new: it hides the pointer, so none is drawn over the shutdown, firmware, kernel and pre-greeter screens, until the guest defines a shape with its own hotspot; a shape whose own hotspot is (0,0) cannot be told apart and stays hidden until the guest sends a different one. Cursor pixels are blended as the premultiplied alpha the guest uploads to its cursor plane. A ripple is drawn at every click vmlab sends and at both ends of a drag, beneath the pointer, so the pointer is never tinted. Captions, key overlays and titles are a video editor's work.

During a display resize, the pointer and click ripples use the scale and letterbox offsets of the held picture until the first pixel of the new screen arrives. Overlay pixels outside the output frame are clipped.

**Sound.** A recording of a VM with `audio = true` has a sound track without an option; `--no-audio` (`no_audio: true`) leaves it out. A VM without it records video only. The track holds what the guest plays, never the microphone, at 48 kHz stereo: AAC in `.mp4`, Opus in `.webm`. vmlab-hv copies the PCM out ahead of the host backend, so host volume, mute and the null sink change nothing in it, and gives it to the recorder on `display.sock` with the time at which each piece is played. The copy never waits: a taker that is too slow loses samples, and the log says so, but the sound device and live playback go on. The recorder places the pieces on the clock of the video, puts silence where nothing plays, resamples a changed rate, and holds at most two minutes for a slow ffmpeg before sound is lost. A picture has its place by the time vmlab-hv made it, and the video is written 150 ms behind the present, so a picture that reaches the recorder late on a busy host still has its own place, also when a pointer move or an input came before it. Only a new screen size, or a connection that goes or comes back, moves the video on to the present. Sound and picture are at most 80 ms apart, also after a break of the guest's stream, a guest reboot, a `vm restart` and a snapshot restore. That holds while the host has processors free for the VM: with too few, vmlab-hv itself makes a picture later than the sound of its moment, and the file has it as the guest showed it. A guest that shows its own picture later than its sound has that in the file too: macOS 13.5 on the M1 does so by 40 to 120 ms, live as in a recording. All sound cards are recorded in the same way: the HDA, the virtio-snd of an aarch64 VM and the USB sound device of macOS on the M1. Idle compression cuts both tracks at the same places. The size and duration limits, the MP4 fragments and the finalising below hold for both tracks. A VM that runs under a vmlab-hv without this way out refuses the start, naming `--no-audio`.

**Idle compression.** Off by default. `--compress-idle[=secs]` (`compress_idle` in opts; threshold 2 s by default) cuts a stretch in which no framebuffer change exceeded a small area — a blinking caret or a clock does not count — and vmlab sent no input, once it is longer than the threshold, to its last half second. A click on a static screen is activity and is never cut. In a recording with sound, a stretch in which the guest plays something at a peak of -70 dB of full scale or more is not idle either: the dither that a guest's mixer adds to silence stays below that, and what a person hears at a normal volume is above it. The sound is cut at the same places as the picture. A stream that only plays silence does not keep a stretch. With a threshold above one minute, sound below that level that is older than a minute at the end of a stretch may be silence in the file.

**Native placeholders.** On vmlab-hv, recording, screenshots and vision negotiate `FRAME_FLAGS` and exclude frames marked `PLACEHOLDER`. A recording attaches while the VM is paused but emits no video until the first guest framebuffer rectangle arrives. This initial wait contributes no video duration or idle cut. After guest output begins, a placeholder holds the last guest picture, as a disconnected display does, and contributes no framebuffer activity to idle detection. Real input still counts as activity. A black guest scanout is guest output, regardless of its pixels. Screenshots and vision wait for a non-placeholder frame within one fixed capture timeout. A recording stopped before any guest output retains the recorder's one-black-frame fallback so the file is playable. QEMU recording is unchanged.

**Timeline.** `--timeline` (`timeline: true`) writes an owner-only `<output>.events.json` beside the video. It lists every input vmlab sent while recording, each stamped in output-video time (through the cuts) and in wall time, plus the cuts themselves. Text events mark the start of typing and omit the typed characters. Key chords remain visible. Without a timeline the recorder keeps no event or cut history.

**ffmpeg.** Found through the host config key `ffmpeg` (a path), else `ffmpeg` on `PATH`, and checked when a recording starts — never at `up` unless `--record` is given — including that the encoder the format needs is built in (`libx264` for MP4, `libvpx-vp9` for WebM, and with sound `aac` or `libopus` too). The refusal names both discovery routes and the missing encoder. Everything else in vmlab works without ffmpeg.

**Ownership and lifecycle.** The lab daemon owns every recording, so it outlives the CLI that started it. One recording per machine: a second start is `conflict`, naming the live file. A container has no display: `unsupported`. A bad extension, size, rate or path is `invalid_argument`; a missing ffmpeg or encoder, or a VNC socket that refuses, is `failed`. A guest reboot in the same QEMU needs nothing. `vm restart` and a snapshot restore replace or rewind the VM under the recording, which continues, repeating the last frame while the socket is gone and reconnecting when the new QEMU's appears, so the result is one continuous file. `vm stop`, `down`, `destroy`, `vm destroy` and the lab daemon's own exit finalise the file — ffmpeg's input closed, the trailer written, the process awaited — before anything else goes. Each video has an independent 8 GiB output limit, even without `--max-duration`. The last packet and trailer can take the file slightly over the limit. The timeline sidecar is separate. `--max-duration` finalises at that length of video; the lab's disk watchdog finalises every live recording when it trips. A start reserves its machine while connecting to the display. Other recordings remain available and shutdown cancels pending connections. The daemon emits `record.started` on successful startup and `record.stopped` on completion, including when a limit or encoder failure ends the recording without a status request.

**Out of scope.** GIF output; recording a template build VM (`vmlab template build` has no `--record`); the microphone; a hidden hardware cursor on a virtio-gpu guest, which never reaches VNC, so the last shape stays drawn.

---

## 12. CLI

Human reports, diagnostics and script streams escape terminal controls and
Unicode direction controls. They display CRLF and LF as line breaks, preserve
tabs and escape lone carriage returns. Guest data
streams (exec stdout and stderr, clipboard, OCR, machine logs, tail and
eventlog) apply this rule independently to each terminal destination.
Redirected data keeps its original text. JSON uses JSON escapes so decoded
values stay unchanged. Interactive shell and console sessions remain raw.

| Verb | Action |
|---|---|
| `vmlab up [vm...] [--wait] [--record vm=path]` | Create/start lab (or subset), run provision scripts; always from the lab file as it is on disk now (§7.1); `--wait` returns only once every machine it brought up is ready (§7.2); `--record` records a VM from its first frame (§11.1) |
| `vmlab down [vm...]` | Graceful stop; clones retained; a full `down` also reaps the lab daemon and releases the lab name |
| `vmlab destroy [--discard-guest-changes]` | Stop and delete clones, lab-local state and dynamic net config. If the daemon does not answer, both this verb and `lab destroy` wait for supervisor release before cleaning up machine runtime directories and deleting local state. Both refuse while a dev machine's workspace holds guest work the host has not taken, unless the flag says to lose it (§19.6) |
| `vmlab lab move <lab> [--from <dir>]` | Run in the lab root that should own a stopped lab (its `vmlab.wcl` declaring the same lab; `<lab>` is the declared name or an instance of it, §3.2): refuses while any of the lab's machines or processes run, or when this root already holds machine data; warns naming each machine the two lab files declare differently; releases the name; moves the working data (`.vmlab/`, or the `VMLAB_WORK_DIR` directory keyed by the root), renaming on one filesystem and otherwise copying, verifying and only then deleting the source; drops `smb/smb.conf` and rebases each `@dev` sync ledger onto the new root; lists each share, volume or workspace folder missing under the new root; and registers the lab from there under the name that root runs it as. `--from` names the old root once the name is released |
| `vmlab status [-v] [--json]` | Machine status, IPs and segments, installed port forwards with their bound host ports (§9.8), plus `dev` (§19.1); `-v` adds raw state and per-kind detail; `--json` prints the status projection |
| `vmlab doctor` | Check Linux x86_64, WSL2 nested virtualization where applicable, read/write KVM access as the running daemon has it, config-weave version and startup tools. Require 2 GiB available RAM and 10 GiB free disk outside a lab. In a lab use summed boot RAM and virtual disk sizes instead, validate (§5.1) and check local templates including versions and variants, TPM and playbook tools. No pulls or boots. Print one ok, warning or missing line per check with fixes for problems, and a note for a device that only some machines need (render nodes, `/dev/net/tun`, `/dev/vhost-net`, `/dev/udmabuf`) when the daemon may not open it. On WSL 2 a note names a distribution with apt whose last update is more than 30 days old. Exit zero only when every check is ok. Notes do not count. |
| `vmlab validate` | Full §5.1 validation, no side effects; reports the effective lab name (§3.2) |
| `vmlab vm start / stop / restart <vm>` | Per-VM power control; `start` wakes a `suspended` VM (§7.2); `start` and `restart` run a clone's pending first boot (§6.1) and take `--record vm=path` (§11.1) |
| `vmlab snapshot create / restore / list / delete` | Per-VM or lab-wide (§7.3) |
| `vmlab worktree freeze <snapshot> / thaw / status` | Freeze the main checkout's lab at an offline snapshot so worktree labs clone from it, undo that, or list generations and the worktrees using them (§21) |
| `vmlab port <machine> <guest-port>[/tcp\|/udp] [--json]` | The host port a running machine's forward to that guest port is bound on, for scripts (§21.7) |
| `vmlab console [--clipboard] <vm>` | Attach viewer |
| `vmlab record start / stop / status` | Record a VM's console to MP4 or WebM, owned by the lab daemon; pointer and click ripples drawn, idle compression and a timeline opt-in (§11.1) |
| `vmlab usb list / attach / detach` | Host USB devices and who holds each; hot-plug one into a running VM with `usb = true` and back (§5.2.1) |
| `vmlab exec [--timeout s] <vm> -- cmd` | Guest-agent exec |
| `vmlab cp <src> <vm>:<dest>` | Copy a host file/tree into a guest via the agent |
| `vmlab app run [--via waypipe\|x11\|console] [--detach] [--clipboard] <machine> -- cmd` | Show one guest program's windows on the host desktop (§20) |
| `vmlab osinfo <vm>` | Guest OS identification as JSON |
| `vmlab script <script.jrh> [--record vm=path]` | Ad-hoc script against the current lab; `--record` records a VM for exactly the run (§11.1) |
| `vmlab logs [lab/][vm]` | Tail/dump JSON-line logs |
| `vmlab dev sync status / flush / diff / resolve` | Workspace syncer state and conflict resolution (§19.6) |
| `vmlab machine capabilities / stats` | Per-machine probed capabilities, including agent features (§19.4); stats: the guest's own metrics from the agent, plus the emulator process's host CPU use |
| `vmlab debug <machine> <operation>` | Whole-VM debugging on x86 KVM vmlab-hv machines: memory, registers, hardware breakpoints, stepping, search, dumps, and GDB or LLDB attachment (§22) |
| `vmlab machine repair-agent <machine>` | Push the shipped agent into a running machine, to iterate on the agent without rebuilding a template, and mark it diverged; `up` runs the same push on a stale agent by default (§19.4) |
| `vmlab template build / status / list / rm / export / import` | Template store; `status` lists running builds and pushes with the build VM's machine reference (§6.1) |
| `vmlab template push / pull / login` | OCI registry distribution (§6.4) |
| `vmlab daemon start / stop / status` | Supervisor control (normally automatic); status lists lab daemons, the supervisor's build, what started it and whether it starts with the machine (§3.1). Every other verb refuses a supervisor or lab daemon of another build than the CLI's (§3), and `daemon stop` is the fix it names |
| `vmlab server …` | *Unfinished, off by default:* server mode. Set up a server, pair a client, choose the server of a lab (§23.6) |

---

## 13. WSL2 considerations (summary)

Everything above was chosen to be WSL2-clean, but to state it once: KVM requires nested virtualisation enabled in `.wslconfig`; networking uses no tap/bridge/macvlan so no WSL kernel or privilege gymnastics; host access from Windows rides port-forwards + WSL localhost forwarding; `$XDG_RUNTIME_DIR` must be verified/created at daemon start (some WSL setups lack it); and the disk-space watchdog matters more here because the ext4 VHDX grows.

---

## 14. Official container image

**Removed from scope before the first release.** vmlab no longer ships a
Docker/OCI runtime image, a Containerfile or a Compose stack; the CLI is the
only deliverable, and a native install beside the host's QEMU (plus the
runtime tools the CLI reports missing by name) is the supported path. The
guarantees the image used to be the proof of still hold on any host: `/dev/kvm`
is the only grant KVM acceleration needs, TCG is the loud-warning fallback
without it, and the default network fabric needs no privileges at all (§1.1,
§13). Template artifacts in OCI registries (§6.4) and `container {}` machines
(§18) are unrelated to this image and remain.

For native releases, `just release::doctor` warns about tracked changes
and untracked inputs that the local build refuses. Release provenance
records the UTC start before building the build image. Display package
staging uses `VMLAB_RELEASE_BASE_URL` for a download override and ignores
`BASE_URL`. See [the release gate](agents/release-gate.md).

---

## 15. Suggested milestones

1. **M1 — Core lifecycle:** supervisor + lab daemon split with socket protocol, WCL schema + validate, template store (import existing qcow2 only), linked clones, start/stop, QMP, guest-agent exec/copy, single NAT'd zero-config segment, logs.
2. **M2 — Automation surface:** Jarrah host module (lifecycle, exec, keys, screenshot, image match, waits), provision scripts, `run`, snapshots both modes.
3. **M3 — Network fabric:** named segments, DHCP + reservations + option 121, DNS + registration + forwarding, port forwards, console/VNC.
4. **M4 — Template builds + shares:** ISO sources w/ URL+hash, media building, build scripts, export/import, profiles complete incl. legacy, SMB shared folders (smbd backend acceptable initially per §7.5).
5. **M5 — Advanced networking + events:** global segments, cross-host attach, inter-segment routing, filtering/redirection + runtime mutation, event handlers, watchdogs, OCR.
6. **M6 — Distribution:** OCI push/pull with chunking and multi-arch indexes, registry auth, lab references to registry templates. (The official container image was later dropped, §14.)

## 16. Resolved decisions

Formerly open; all resolved 2026-06-12 and folded into the sections referenced:

| # | Decision | Resolution |
|---|---|---|
| 1 | Default DNS suffix | `vmlab.internal` (§9.5) |
| 2 | Auto-subnet pool | /24s from 10.213.0.0/16, overridable in host config (§9.4) |
| 3 | NAT defaults | No NICs = no network; declared segments NAT off; `nic { nat = true }` shorthand → per-lab built-in NAT segment (§9.7) |
| 4 | Snapshot mechanism | qcow2-internal wherever possible — keeps disk clean; external only where internal can't meet the contract (§7.3) |
| 5 | Cross-host auth | Pre-shared key, kept deliberately simple (§9.2) |
| 6 | OCR binding | Implementation detail; §10.3 API binds |
| 7 | Jarrah runtime location | Inside the lab daemon — co-located with events and state (§3) |
| 8 | OCI chunk default | 512 MiB zstd; sized against GHCR's 10 GB/layer limit and 10-minute upload timeout (§6.4) |
| 9 | OCI media/artifact types | `application/vnd.vmlab.*.v1` family; freeze before first public push |
| 10 | Lab-daemon crash handling | Supervisor marks failed + emits event; no auto-restart — restart policy belongs to script handlers (§3, §8) |

---

## 17. Out-of-scope ideas recorded for later

vhost-user / tap fast paths per segment; SPICE; a TUI; daemon inter-segment routing policies beyond pair allow; PCAP capture per segment (the switch sees everything — cheap and very lab-useful, first candidate for v1.1); record/replay of input scripts; per-lab resource limits (the per-lab daemon makes a cgroup subtree per lab a natural extension); replacing the interim smbd share backend with the embedded SMB2 server (§7.5) if v1 ships with smbd.

---

## 18. Lab containers (micro-VM)

Labs may declare **OCI containers** alongside VMs. A `container` block names a
standard container image (`nginx:1.27`, `ghcr.io/owner/app@sha256:…` — Docker
Hub shorthand normalises to `registry-1.docker.io`) plus compose-style
configuration: `env {}` variables, `volume {}` binds and named volumes,
`entrypoint`/`command`/`workdir`/`user` overrides, `port {}` host forwards, a
`healthcheck {}`, and `nic {}` blocks identical to VM NICs.
VM and container names share one namespace: DNS, `depends_on` waves,
`forward { to = "name:port" }` targets, and configuration steps all resolve
across both kinds. A container with no NICs is air-gapped and still
reachable via `exec`/`cp` over the agent channel. Validation requires a NIC
for port forwards and for volumes that fall back to SMB. If the host's
`virtiofsd` can serve every volume, the volumes need no NIC.
Within each container, `env` names and `volume` targets must each be unique.
Both comparisons are case-sensitive. Validation compares absolute targets
after collapsing repeated slashes and resolving `.` and `..` lexically,
stopping at the container root. A volume cannot target that root.

**The BusyBox shim is a fallback, last on `PATH`.** cinit copies a static
BusyBox into every container's scratch layer at `/.vmlab/busybox`, with an
applet directory `/.vmlab/bin`, so a distroless image with no shell still gets
a working `vmlab exec` and `vmlab shell`. The agent appends that directory to
the **end** of the `PATH` an exec or shell runs with (the image's own, else the
`login.defs` superuser path), so the image's `mount`, `ps` and the rest win
and BusyBox answers only for what the image lacks; ahead of them it shadowed
util-linux's `mount` in a `debian:12` container, which silently remounted
without the `/etc/fstab` options.

**Architecture.** Every container runs in a **micro-VM**: a pinned Alpine
`linux-virt` kernel + purpose-built initramfs (`vmlab-cinit` as PID 1,
spawning `vmlab-agent`), booted directly with `-kernel/-initrd`. Its `cpus` and
`memory` resolve through the §5.2 chain — the container block, then its
`profile` (there is no template layer) — and there is no built-in default,
because what a micro-VM needs depends entirely on its image: a container that
neither declares a size nor names a profile supplying one is a §5.1 validation
error rather than a guess it silently OOMs under. The shipped `container`
profile carries the conservative floor of 1 vCPU / 256 MiB. The image's layers
are flattened (whiteout-aware, tar-level, no host privileges) into a squashfs
mounted read-only, with a per-container scratch qcow2 as the overlayfs
writable layer. Both the survey and the pass that writes the merged tar
verify each full decompressed layer against the image config's `diff_id`.
Config reaches the guest as a
`ContainerSpec` pushed over the ctl channel (the virtio-serial port that also
carries lifecycle events and stop/resync commands). The host rejects an
incompatible first `boot` announcement. On the same connection it ignores
later announcements with a different version and answers matching replays
with the spec. Event lines may contain up to 64 KiB before the newline.
The host skips longer events and continues reading. Host commands, including
the spec, are limited to 4 MiB of JSON per line including the newline. The
host refuses larger commands and cinit skips oversized lines through the
next newline. Volumes attach as
**vhost-user-fs devices** — one `virtiofsd` per volume, spawned by the lab
daemon with `--migration-mode` where the binary has it (§7.5) so its FUSE
session state rides the snapshot's migration stream — mounted natively by cinit (`mount -t
virtiofs`) before the network is even up; a volume-carrying micro-VM's RAM
switches to a shared `memory-backend-memfd` (a vhost-user requirement).
Hosts without a `virtiofsd` binary, or whose `virtiofsd` lacks `--readonly`
when a volume is read-only, fall back to the v1 transport: SMB
shares served by the lab daemon at the segment gateway — the same
bundled-`smbd` mechanism as §7.5 shared folders — mounted by cinit over
CIFS once the network is up. No 9p device is ever attached (it would add a
migration blocker and break online snapshots, §7.3). Ownership on volume
files is mount-level, not per-file container uid/gid. This preserves the
rootless baseline (§1.1, §13): containers need **no** `--privileged` or added
capabilities — `/dev/kvm` only, with TCG fallback without it. The optional
eBPF network fast path uses its own narrowly scoped grants.

**Networking.** A container NIC is a VM NIC: the same `-netdev stream` unix
socket into the segment switch, the same DHCP lease/reservation, DNS
registration (`<name>.<lab>.<suffix>`), NAT egress, and L3 rules. At startup,
if DHCP supplies DNS servers, cinit writes them to `/etc/resolv.conf` and
lists any distinct DHCP domain suffixes (option 15) in NIC order on one
`search` line. Without servers it leaves the file alone. `port {}`
blocks are sugar for the segment forward machinery, installed against the
container's lease when it turns ready and re-installed after restarts. A
`port {}` that omits `host` gets an automatic host port, exactly as a
`forward {}` that omits `host_port` (§9.8): picked when installed, kept across
restarts while the lab daemon runs, shown by `vmlab status`.

**Lifecycle.** Image references resolve like registry templates (§6.4): the
digest resolved at first pull is pinned in lab state and never re-pulled
implicitly; `vmlab container destroy` (or editing the `image =` line) clears
the pin. **A writable layer cannot change image.** The scratch qcow2 is an
overlayfs upper layer, valid only over the rootfs it was made on, so the
manifest digest it was made over is recorded beside it
(`.vmlab/containers/<name>/scratch-image`). Each file is published by
rename once complete, the digest first. If creation stops before the disk
appears, the next start replaces any leftover digest. When the pinned digest differs
while the layer exists (an edited `image =` line, or a tag pulled again to
another digest), `up` and `container start` refuse to boot it. `up` refuses
before starting anything when the new image is already cached, and at that
container's start when it had to be pulled first. Neither boots the old
layer over the new image nor deletes it. The refusal names both digests, the
declared reference and the way forward: `vmlab container destroy <name>` (or
`vmlab destroy`), or putting the image line back. A layer made before the
record existed is taken to be of the image pinned at its next start. The
supervisor pre-pulls images with `container.pull.*` progress
events before spawning the lab daemon. Readiness is two-stage — process
started, then the first passing healthcheck (when declared) — and gates
`depends_on` waves. When a healthcheck exits or times out, cinit kills
any remaining probe processes, including children in separate sessions.
An online restore clears the cached health verdict when the snapshot loads.
After the container resumes, the daemon asks cinit to replay lifecycle events.
If the request fails, the daemon logs a warning and completes the restore,
including the clock policy and `snapshot.restored` event (§7.3).
For a container with a healthcheck, health is unknown and `is_healthy()`
returns false until cinit replays a verdict or reports a new one.
Events `container.starting/ready/stopped/crashed/unhealthy`
are bindable with `on {}`. After the micro-VM exits, the daemon waits up to
five seconds for that run's exit code or ctl channel closure. Unless a stop
was requested, zero means a clean exit and a missing or nonzero code means
a crash. The stop ladder mirrors VMs: in-guest stop signal +
grace, then guest shutdown, then kill. During setup cinit acts on a stop
even while mounts or DHCP are pending and powers off without launching.
In idle mode cinit sends SIGTERM to the agent and session processes, waits
up to the requested grace period and sends SIGKILL to any survivors before
power-off. Container stdout/stderr is the serial
console log (`vmlab container logs [-f]`). The guest decides how much it
writes there, so the host bounds both ends: vmlab-hv keeps a serial log under
64 MiB by dropping its older half, and a read takes the end of the file, never
the whole of it, with a byte that is not UTF-8 replaced.

**Snapshots.** Containers are snapshottable with full VM parity (§7.3).
Offline snapshots capture the scratch disk; online snapshots capture scratch
+ RAM + device state, both as qcow2-internal snapshots on the per-container
scratch qcow2 (the read-only rootfs squashfs is immutable and outside the
snapshot). The power state recorded at capture drives restore exactly as for
VMs — an online snapshot resumes the container mid-flight, process state and
all — and lab-wide snapshot verbs cover containers alongside VMs. Volume
contents are host state outside snapshot scope, exactly like §7.5 shares —
restore never rolls back volume files. virtiofs volumes survive restore
natively: `virtiofsd` transfers its session state through the snapshot
(open handles included), validated for online reload and
restore-much-later into a fresh daemon. On the CIFS fallback, like a
restored VM's SMB session the volume's session is stale TCP the client
re-establishes (the micro-VM mounts with `echo_interval=5`, so the first
post-restore volume access stalls seconds, not minutes). Each snapshot
records the container's
pinned image digest; restoring under a different pin fails (the writable
layer is only valid against the same rootfs).

**Deliberate exclusions.** Named volumes are lab-scoped, shared
by name, and survive `down` and per-container destroy; only lab `destroy`
removes them. Cross-arch containers (image arch ≠ host arch) are out of scope
for v1, as is a crun/native runtime backend (recorded as a possible fast path
if micro-VM start latency ever matters).

---

## 19. Dev machines

Any lab machine — VM or container, Windows or Linux — may be designated the
lab's **development environment** with a `@dev` decorator. A dev machine is a
machine with a **synced workspace**: a guest-local copy of a canonical host
source tree, kept in step both ways by vmlab's syncer (§19.6). The build, the
tests and the terminal run guest-side, against real guest paths, the real
toolchain and — where the lab has one — the real domain identity. The developer
reaches the machine with `vmlab shell` and `vmlab exec`, as a declared login
(§19.2).

The bar is **parity, not novelty**: what devcontainers give a Linux developer,
for a Windows application on a real domain. Nothing else serves that case, which
is why it is the case that has to work.

Two things are specified here and only one of them is dev-specific:

- **Identity** (§19.2) and the agent capabilities behind it (§19.4, §19.5) are
  *general*. `vmlab shell --user admin mem01` works on a machine carrying no
  `@dev` at all. They live in §19 rather than a section of their own because §19
  is why they exist.
- **The dev machine** is the workspace (§19.6) and the verbs that are
  meaningless without one (§19.7).

**One contract, every machine kind.** Where the two guest families differ, the
difference is absorbed by the **profile** (a default workspace path) or by the
identity floor (§19.2), never by a branch in the mechanism.

### 19.1 The declaration

```
lab "probe" {

  segment "corp" { subnet = "10.77.0.0/24" dns { server = "10.77.0.10" } }

  vm "dc01" {
    template = "x86_64/windows-server-2025"
    nic { segment = "corp" ip = "10.77.0.10" }
    provision "provision/dc.jrh" { }          # creates PROBE\dev, PROBE\admin
  }

  @dev(default = true, workspace = "./src", workspace_guest = "C:\\src")
  vm "dev01" {
    template   = "x86_64/windows-server-2025"
    depends_on = ["dc01"]
    nic { segment = "corp" }

    login "dev"   { user = "PROBE\\dev"   password = "vmlab123!" default = true }
    login "admin" { user = "PROBE\\admin" password = "vmlab123!" }

    provision "provision/join-and-tools.jrh" { }
  }

  @dev(workspace = "./src")
  container "buildbox" {
    image = "mcr.microsoft.com/dotnet/sdk:9.0"
    cpus = 4  memory = 4GiB
    nic { segment = "corp" }
  }
}
```

**`@dev` is a decorator, not a child block**, because it states something
*about* the machine rather than configuring something *inside* it — nothing it
carries is a setting the guest ever sees. A lab-level `dev { machine = "…" }`
was rejected on §5.1's existing rule that configuration is declared inside the
machine it targets, so there is nothing to cross-reference.

**Cardinality is many, and zero is normal.** Any number of machines may carry
`@dev`; most labs are not dev labs. The **default dev machine** is the one
carrying `default = true`, or — where none does — the only machine carrying
`@dev`. A lone dev machine therefore writes a bare `@dev` and never meets the
concept. "First in file order wins" was rejected: declaration order already
means something in vmlab (§5.1), and overloading it would let a block reorder
silently move the default. Note that `default = true` is the **lab file's**
choice, so it is the same for everyone who clones the repo; a developer who wants
another dev machine names it on the command line or in `VMLAB_DEV_MACHINE`
(§19.7).

**Arguments are admitted by a three-part rule**, not by a list. An argument
earns a slot on `@dev` only if it is all three of: **per-machine** (it differs
between two dev machines in one lab), **not already expressible** in an existing
block, and **a declaration the lab author owns** — not a per-developer choice
and not host-side state. The rule, not the current list, is the contract.

Ruled out by it, each for a stated reason rather than taste:

- **Ports.** Container `port {}` and §9.8 forwarding already express them. A dev
  machine's ports are ordinary ports, and they are **declared, not discovered** —
  vmlab does not watch a guest for listening sockets. A runtime forward (§9.8)
  is the ad-hoc path.
- **Toolchain and package lists.** That is `provision {}` / `playbook {}`
  (§19.4). `@dev` never grows a list duplicating config-weave.
- **Ignore rules and dotfiles.** Developer-owned; they live in the repo tree
  (§19.6) and in the developer's own tooling.
- **Identity.** It outgrew the decorator: `exec`, `shell` and `vmlab cp` reach
  every machine, so `vmlab shell mem01` needs an answer on an unmarked machine
  too. Identity is declared machine-level (§19.2).

That leaves `default`, `workspace` and `workspace_guest`.

**Every argument is optional, and a bare `@dev` is a complete dev machine.** Unset arguments resolve **`@dev` argument > profile > vmlab floor**,
with a hard error where nothing supplies a value and no floor is sensible — the
call §18 already made for container `cpus`/`memory`. Defaults are
profile-sourced because they are guest-OS-shaped (a workspace path is `C:\src`
on Windows, `/src` on Linux and `/Users/Shared/src` on macOS), and `profile_schema.wcl` already carries
non-hardware behaviour keys. Two guardrails: this resolver is **separate from
ADR-0008's**, which is *the* route for hardware precedence and must not be
muddied by something that is not hardware; and a profile with no dev keys still
hosts a dev machine — a missing key means "the floor applies", never "this
profile cannot be a dev target", or `@dev` on the `custom` profile would be
impossible.

**`@dev` is projected and designable like any other part of the schema**
(ADR-0005). WCL's decorator-schema introspection returns declarations in the
same shape `projection.rs` already consumes for block fields, so the rendered
reference reaches it with no special case.

**Validation.** The decorator's own errors — an undeclared `@dve`, a wrong-typed
or unknown argument, `@dev` on a `nic {}`, a repeated `@dev @dev` — come from
WCL, which validates instance decorators against their declaration and their
declared applicability (`@applies_to(on = [:block], kinds = ["vm",
"container"])`). What WCL cannot see is the cross-block case, so §5.1 gains one
rule for `@dev`: **more than one `@dev(default = true)` in a lab is an error,
naming both machines** — the same class as the existing duplicate-static-IP
rule.

> **✔ Prerequisite, met.** Validated instance decorators were WCL work that
> landed after the `wcl_lang` revision vmlab pinned. The pin now carries them,
> and the schema projection reflects decorator declarations alongside block
> fields, so `@dev` is ordinary schema work.

### 19.2 Identity — who you are on the machine

**The machine declares who you are, and vmlab logs you on as them.** Identity is
a property of the machine, not of the command, and is declared with a repeatable
`login "<label>" { user, password?, elevated?, default? }` block on `vm` and
`container`, or on a template whose build created the account. A child block rather than flat fields because the account and its
secret are meaningless split, and because `elevated` needs somewhere to land.

**A surface selects a login by its *label*.** `vmlab shell dev01` runs as the
default login, `dev`; `--user admin` as `admin`. The raw account name is
accepted as an alias for its label, but the label wins, so one account may be
declared twice at different elevation.

**The secret goes in the lab file, plainly.** The account exists because the
lab's own provisioning created it, so the same string is already sitting in
`provision/dc.jrh` in the same repo — in a synthetic lab the password *is*
lab-author-owned, which is exactly how it passes §19.1's third clause. This is a
decision about what a lab *is*, and it buys the absence of a great deal: **no
credential store, no login verb, no Jarrah credential API, and no second WCL
dependency** (WCL has no environment or file interpolation, so "declare it but
do not commit it" was never available). Consistent with §1.2 — vmlab is not a
security boundary.

**A template may declare the same login blocks.** Its build records them in
the store entry's `template.wcl`, with plaintext secrets: the template's own
build already contains them, for example in an unattend file. A push publishes
those passwords in the OCI config blob to anyone who can read the template.
Store and registry imports enforce the same account spelling rules as local
declarations, unique login labels and at most one explicit default. A clone whose
machine declares no logins inherits all of its template's logins in declaration
order. A machine declaring any logins inherits none. There is no merging.
Inherited logins are marked as coming from the template in machine information.

**An inherited login is never the machine's default identity**, even when it
is the only login or declares `default = true`. `--user <label>` and
`as_login(label)` may select it explicitly. Otherwise `exec`, `shell`,
provisions, and the workspace syncer retain the agent identity.

**Precedence: CLI flag → Jarrah → `login {}` → agent identity.** `vmlab shell
--user admin dev01`; `--user`/`--password` on `exec`/`shell` for an account the
lab file never declared; Jarrah can both *read* the declared login (so a
provision script creates exactly the account declared, rather than the password
existing in two places that drift) and override it. A second ad-hoc identity is
a flag, not a schema addition.

**Everything a person invokes defaults to the declared login; everything vmlab
does on its own behalf keeps the agent identity.** Person-invoked: `exec`,
`shell`, `vmlab cp`, `push`/`pull`. vmlab's own: `provision {}`/`playbook {}` steps, share mounting,
readiness, metrics, tail, shutdown. The dividing argument is the bootstrap and
it is decisive rather than stylistic — `PROBE\dev` does not exist until
provisioning creates it, so a lab whose provisioning ran as the declared login
could never stand up its own domain, which is the case this section exists for.

> **The rule, with its one exception: vmlab's own machinery runs as the agent
> identity, except where it produces the developer's files.**

The exception is the workspace syncer (§19.6), which writes as the machine's
default login. Otherwise it writes `C:\src` as SYSTEM and the developer owns
none of their own source tree — build outputs beside SYSTEM-owned files, saves
hitting ACL errors on some files and not others, `.git` objects owned by a
principal the user is not. Two consequences: the syncer **starts after
provisioning**, not at machine-ready, and it shares the developer's cached
logon, so a file created by sync and one created in the shell are
indistinguishable. With no `login {}` declared the floor applies and the tree is
SYSTEM/root-owned — still correct, because a shell on that machine is
SYSTEM/root too. **Ownership always matches whoever works in the tree.**

**The floor needs no new spelling.** `--user SYSTEM` on Windows and `--user
root` on Linux *are* the agent's identity, so the agent treats them as "spawn
directly, no logon". Stated plainly because it is a real break: on a machine
that declares a `login {}`, `vmlab exec` and `vmlab push` **stop being
SYSTEM/root**, and pushing into `C:\Windows\System32` starts failing where it
used to work. Only machines that opted in are affected, and it is what makes "I
am the dev user on this box" true in every verb rather than in one.

**Elevation is declared, defaults to `true`, and is Windows-only.** Elevation
belongs to the identity rather than to one command, so it is a field on a
*labelled* block rather than a flag: selecting the label selects the
elevation.
It defaults true because the parity bar is devcontainers and a devcontainer
gives you root; `elevated = false` serves the real but rarer "test as a standard
user" case, and §19.6 names the two ways it degrades the workspace. Without the
field a **local** admin would land filtered under
`LocalAccountTokenFilterPolicy` while a **domain** admin would not — an
invisible distinction to declare against. An elevated session is a deviation
from what a real interactive logon gives; §19 says so rather than leaving it
implied.

**Windows mechanics — four requirements, each of which silently breaks something
if missed.** All four were settled against a live offline domain (a Server 2025
DC plus a domain-joined member), not inferred:

1. **`LogonUser` with `LOGON32_LOGON_NETWORK_CLEARTEXT`.** The agent runs as
   LocalSystem and mints a real logon, which carries a **real initial TGT**
   (`initial pre_authent`) and genuine network credentials — unlike the
   `KERB_S4U_LOGON` identity-without-credentials a key-authenticated Windows
   sshd produces. `BATCH` and `SERVICE` are refused outright (1385) and `INTERACTIVE`
   is refused **on a domain controller**, where "log on locally" is not granted
   to ordinary users — so choosing `INTERACTIVE` would quietly make "the DC is
   my dev machine" impossible. `NETWORK_CLEARTEXT` works on both machine kinds,
   trips no policy on either, and still yields the full TGT.
2. **`LoadUserProfileW` before `CreateProcessAsUserW`.** It *creates* the profile
   on demand for a never-logged-on domain user. Skip it and `USERPROFILE` is
   `C:\Users\Default` — shared, wrong, and silent, with every tool that writes
   under `$HOME` scribbling into it.
3. **`AdjustTokenPrivileges`.** SYSTEM holds `SeAssignPrimaryToken` and
   `SeIncreaseQuota` **present but disabled**; `CreateProcessAsUserW` fails
   until the agent enables them.
4. **The linked token** where the account has one, for `elevated = true`.

**A Linux session is a real login, not a `setuid`.** The cheap implementation
gives the right uid and nothing else — no `XDG_RUNTIME_DIR`, no PAM, no systemd
user session, no keyring — which surfaces as rootless podman failing while
`$HOME`-relative things work. The session must be indistinguishable from having
logged in: `HOME`, `USER`, `LOGNAME`, `SHELL` and supplementary groups from the
passwd entry, cwd at `HOME`, a login shell, and `XDG_RUNTIME_DIR` where the
guest has logind — realised through the guest's own login machinery (so PAM
runs) where it exists, plain `setuid` where it does not. That is the same
standard `LoadUserProfileW` sets on Windows.

PAM requires a numeric uid to resolve to an account name. The setuid route
also accepts numeric ids absent from passwd for minimal images. The session
enters the requested working directory under the login's credentials. PAM
sessions receive environment overrides outside the process argument list.

**A macOS session takes the PAM route.** Its `su -l` reads `/etc/pam.d/su`,
whose session stack is `pam_launchd`, so the process lands in the account's
own per-user launchd domain — the nearest thing to a login macOS has outside
the GUI. Accounts come from the directory service (`getpwnam_r`,
`getgrouplist`), not `/etc/passwd`, which holds none a person logs in as.
macOS has no `/run/user`, so there is no `XDG_RUNTIME_DIR`; launchd hands a
per-user process `$TMPDIR` instead. A file session reads as the account
through `pthread_setugid_np`, Darwin's per-thread credential, which — unlike
`setfsuid` — carries the account's groups too and fails rather than leaving
the thread root.

**Floors differ by machine kind and nothing else.** A VM with no `login {}`
falls to the agent identity. A container falls to the user cinit already
resolves: the declared `user`, else the image's `USER`, else root — which is
devcontainers' `remoteUser`/`containerUser`, and costs nothing because Linux
needs no credential to become that user.

For a container workload and its healthcheck, cinit resolves a user name or
UID through the image's `/etc/passwd` and includes memberships listed for that
account in the image's `/etc/group`. An explicit group name or GID selects
that group alone. A UID absent from passwd has no additional memberships.

**The cached logon** is keyed on **(account, secret, machine)** — not on the
label, so two labels naming one account share a session, and a changed password
mints a fresh logon rather than failing against a stale token. It lives while
any channel uses it plus a bounded idle grace, is **recycled at idle once older than its Kerberos ticket
lifetime** (a dev box left up over a weekend would otherwise wake holding a
logon whose TGT expired days ago, surfacing as "the share stopped working" with
no visible cause), and **never survives the machine stopping**.
`LoadUserProfileW` pairs with it — loaded when minted, unloaded when dropped, or
the user's registry hive stays mounted for the machine's life. One measured
logon costs ~97 ms, so logon latency is a non-issue.

This makes **"the file transfer's logon is the shell's logon" true by
construction rather than by discipline**: `vmlab cp` and Jarrah push/pull
resolve the same (account, secret) as the shell, so they land on the same cached logon, the same `LogonId` and the
same view of mapped drives. Verified — three processes from one cached token,
one `LogonId`, one ticket cache.

**The lab's share credential must be injected into each minted logon**, before
anything is spawned. This is a **correction to §7.5**, not an addition: the
agent's own mounts run as SYSTEM and land in the global DOS-device namespace, so
every session *sees* the drive letters while each logon authenticates
separately. A network logon has no credential store. The agent impersonates
the logon and uses `WNetAddConnection2W` to open `\\<gateway>\IPC$`,
an SMB session bound to its `LogonId` that every later open of a share on the
gateway rides, and that lives as long as the cached logon does. Only SMB is
affected; virtiofs mounts through a service-owned global device with no
credential, and Linux mounts are global in a shared namespace.

**vmlab never creates a guest account.** That is `provision {}`/`playbook {}`'s
job by §19.1's second clause, and it costs nothing in the flagship case anyway:
a member server's SYSTEM has no domain rights, so vmlab *cannot* create
`PROBE\dev`. Creating local accounts only would be a half-rule that works on one
machine and not the next.

**Failure is loud, never a fallback.** A declared account that does not exist, or
a wrong secret, fails naming the account and the machine. Falling back to the
agent identity would leave commands mysteriously running as SYSTEM and writing
into `systemprofile`.

**§5.1 gains three rules:**

> - `login { user = … }` with no `password` on a **Windows-family** profile is a
>   validation error — the agent is SYSTEM and every credential-free route is
>   the one Windows OpenSSH's S4U logon already disqualified.
> - `elevated` on a **Linux-family** profile is a validation error — root is
>   root, and a non-root user is not elevatable without sudo.
> - More than one `login` with `default = true` on a machine is a validation
>   error, naming both.

A lone machine-declared `login {}` is the default implicitly, matching
`@dev`'s shape. Template-inherited logins never participate in this rule.

### 19.3 The SSH facade

Removed.

### 19.4 What the guest must already have

**Two things, and only two: the agent, and the toolchain.** The workspace path is created by the syncer rather than
pre-installed. The image is otherwise a stock template.

**The toolchain is the lab author's `provision {}` / `playbook {}`, and the
declaration grows no package list.** The instinct to add one was worth testing,
because what actually makes devcontainers usable is not `postCreateCommand` but
**features** — and "write a provision script that installs VS Build Tools" is
not obviously parity with that. It survives because vmlab's equivalent already
exists and is stronger on that axis:

> **A distributable template (§6.4) is vmlab's answer to devcontainer
> *features*.** A `windows/dotnet-dev` template pushed to a registry is
> installed once at build time and pulled by every developer, instead of
> re-running a feature install on every rebuild; playbooks are the declarative
> convergence surface for the remainder.

That equivalence is stated here explicitly so it is not relitigated during
implementation.

**Two further preconditions of a dev-capable image**, which join the agent and
the toolchain rather than being worked around silently: the guest must be
**symlink-capable** (`SeCreateSymbolicLinkPrivilege` or Developer Mode on
Windows), and a full Linux VM's own kernel must be recent enough that `inotify`
survives an overlayfs copy-up — container micro-VMs are covered by the kernel
vmlab itself pins, so this can only bite on a VM.

**The agent gains two capabilities, advertised as feature strings in its
handshake:**

| Feature | Serves |
|---|---|
| `fileops` | the offset-addressed file vocabulary backing `vmlab cp`, Jarrah push/pull and the workspace syncer |
| `watch` | the recursive guest tree watch backing the workspace syncer |

Guest-to-host `vmlab cp` and Jarrah `copy_from` refuse symlinks anywhere
in the host destination path, including dangling links. Regular-file pulls
need a first space measurement and room to stage the entire file alongside
any old copy. They reserve 5% of filesystem capacity, capped at 1 GiB and
half the space available. Every 64 MiB a new measurement can reduce the
remaining allowance. A failed measurement leaves that allowance in force.

`fileops` and `watch` are named separately rather than as one coarse `dev`
because they have independent consumers — `vmlab cp` has no interest in a tree
watch. `watch` lives in **the agent**, not a second guest binary:
a separate daemon would be a second thing to bake into every template, a second
install path, a second skew axis and a second thing the repair verb must know
about, for code that has to sit on the same channel anyway. **User-logon spawning
gets no feature string** — the existing set is consumer-shaped, one per thing a
user does, and a logon is a modifier on how sessions are spawned rather than
something the agent serves.

**`PROTO_VERSION` stays 2**, on a structural argument rather than a
compatibility one. The host refuses a mismatched handshake **before any channel
opens**, and the repair verb below pushes a binary *over the agent channel* — so
a bump would make the agent unrepairable on exactly the machines that need
repairing, with no fallback, because the only other execution path into a guest
is screen keystrokes. A bump would also be a blackout rather than a degradation:
v2 is baseline for readiness, IP discovery and the shutdown ladder, so a v3
requirement would take `exec`, `terminal` and *ready* with it. Feature-string
degradation is the precedent already in tree.

**Repair is a tool; `up` refreshes a stale agent — and this paragraph is a
*VM* statement.** The agent enters an image exactly once, at build (§6.1,
§7.4), and a rebuild remains the only route that leaves a machine matching its
template. Alongside that, a **machine-scoped verb pushes the host's shipped
agent binary into a running machine on demand and marks that machine
`diverged`**. It exists because a 15–45 minute Windows rebuild to pick up an
agent change is otherwise the inner loop of developing the agent itself. It
sits under `vmlab machine`, beside `capabilities` and `stats` (§12).

**`vmlab up` (and `vm start`) runs the same push by default.** Once a VM's
agent first answers — after a first-boot provision, which is the template's
and runs under the agent the template sealed, and before any `provision {}`,
so provisions see the current agent — `up` compares the agent's version stamp
(`agent=<rev>`, compiled into the handshake by `guest/build-agent.sh` and
written to the asset's `VERSION`) with the stamp of the asset the repair verb
would push. **The host is the source of truth**: a different stamp in either
direction is replaced. An agent whose handshake predates the stamp is judged by
the host's record — the asset last pushed into the machine, else the
template's sealed `agent_version`. An empty or `unknown` fallback stamp skips
the refresh. After a push the machine is marked `diverged` exactly as
a repair marks it, `machine.agent_updated` is emitted, and `up` prints
`agent: updated "<vm>" (<old> → <new>)`. **`up` never starts waiting on a
machine just to refresh it**: the refresh runs inline only for a VM `up`
already waits on — one with a first-boot, a provision or playbook, or a
dependent. Any other VM (and every `vm start` that owes no first boot) is refreshed in the background
at its next handshake, with the event, the daemon log and the diverged mark as
its only report; a guest that never answers is never waited for. **Either way
the machine is not reported ready until that refresh has finished**, succeeded
or failed — whether `up` runs it inline or the handshake does: the refresh
restarts the agent, so a machine reported ready first would hand whoever waited
on it — `wait_ready`, a dependent, `status`, a second `exec` — a channel about
to close. `vm.ready` is emitted, and forwards installed, at that true
readiness. **And nothing else reaches the agent while it is being replaced.**
Readiness alone was not enough: `up` returns without waiting on a machine
nothing waits on, so a `vmlab exec` issued right after it met the background
refresh mid-flight — handed the very connection the push then shut down
("agent channel closed during exec"), its process killed in the restart (exit
137), or handshaken with the agent on its way out and cut off when the new one
answered its ping as somebody else. So the push holds the machine's agent
channel from before it hands the guest the binary until the new agent has
answered a handshake under its own instance (the agent's Hello and Pong name
it; a reconnect answered under the old instance, or the old stamp, is a
restart that did not happen). Every other caller — `exec`, `shell`, `cp`, a
script, a probe — waits for the hold to end, up to four minutes, then fails
naming the replacement, and what it gets afterwards is the new agent. `up`'s
refresh takes the hold the moment the agent is up, before its own handshake
and comparison, so an `exec` that arrives as `up` returns waits for the
decision; a machine found current releases it a handshake later. A session
already open on the channel when the push begins is let finish first, up to
a minute, before the restart. The same hold covers `repair-agent`. **A
reconnect answered by the agent told to restart is a restart not yet taken
effect, and is waited for**: on Windows the service bounce lands seconds
after the restart command returned (the restart script sleeps before `sc
stop`), so the push's first reconnect was routinely the old agent's — the
refresh was reported failed, the machine went ready, and the bounce then
landed under the first `exec` after `up`. The old agent answering is pinged
until it stops answering or another instance answers, then handshaken again,
up to the two-minute reconnect budget; only then is "the service did not
restart onto it" reported. The hold applies only where a refresh can run — a machine opted out,
a container, the legacy tier or one with no sealed agent is ready at its
handshake as before, and one already current is held only for the comparison —
and it is bounded: past five minutes the machine is reported ready on whatever
agent answers and the refresh finishes in the background. A machine that was
already running and ready when `vm start` was asked is refreshed beside its
callers, there being no readiness left to hold. A
refresh **never fails `up`**: a
failure is a `warning:` naming the machine and the reason, the event carries
the error, and the binary was staged beside the running one, so the old agent
is left in place. A machine stopped while its refresh still waited for the
agent is not a failure: nothing was pushed, so there is no `warning:`, and the
event says so — `ok = false` with `stopped = true`. It is skipped silently where it cannot apply — a container
(below), the legacy tier (§7.4), a machine whose artefact sealed no agent, or
no shipped asset for the guest's OS and arch — and is off inside a template
build, which seals the agent it staged. This trades *same template → same
machine* for a current agent by default; **`agent_update = false`** on the
`vm` block, or on the `lab` block for every VM (the `vm` wins), restores the
old behaviour, under which the template's sealed `agent_version` stays the
truth about the clone.

**On Windows the agent's directory belongs to the administrators.** The
service runs as SYSTEM from `C:\ProgramData\vmlab`, and a directory made
there with a plain `mkdir` inherits a list under which every local account
may create files in it — a DLL beside the service executable, or the staging
file ahead of a push. So the bootstrap `install.cmd` gives the directory to
Administrators and sets its whole access list before the binary lands:
nothing inherited, full control for SYSTEM and Administrators, read and
execute for Users. A push sets the same list first, which repairs a machine
whose template was built before the installer did. It then frees the staging
name — a file already there is renamed aside, never deleted recursively — and
refuses, with nothing written, when the directory cannot be secured or the
name is still taken. After the transfer the staged file must be owned by
Administrators or SYSTEM, or it is not put in place. A file that a local
account put in the directory before the list was set is not removed.

**Status reports the agent that is running, not the one that was sealed.** A
VM's status projection carries one `agent_version`: the stamp its agent's last
handshake since this start reported, falling back to the template's sealed
stamp only before an agent has answered or while the machine is stopped. A
refreshed or repaired machine therefore reads as the agent it now runs, and
`agent_diverged` (`diverged=yes` in `status -v`) is what says that differs from
its template. **An agent that restarts inside the guest is handshaken again**:
a service restart, or a guest reboot QEMU's chardev outlives, leaves the host's
connection open to a new agent that answers its pings, so each agent process
names itself with an instance id in its handshake and every pong, and a pong
from another instance makes the host drop the connection and handshake afresh
the next time anything reaches for the agent. The version, the features every
surface gates on and the status stamp are then the running agent's. The id is
an optional field, so `PROTO_VERSION` stays 2; an agent that names none (an
older one, the legacy tier) is taken at its word as before.

None of that applies to a container. **A container micro-VM's agent lives in the
initramfs guest asset**, not in any image, so it tracks the host's installed
vmlab and cannot go stale; the repair verb is meaningless there and says so,
and refreshing means reinstalling the guest asset.

**The workspace checks `watch && fileops`** over the features the handshake
probed — a projection over probed facts (ADR-0004), never an inference from
machine kind or from the template's sealed `agent_version`, which is a
free-form string. A template built with the agent disabled cannot host a
workspace, by construction.

### 19.5 What the agent gains on the wire

Two vocabularies, deliberately unalike — which is the check that neither was
cargo-culted from the other. `fileops` is an out-of-order RPC session, `watch` a
single-request-at-a-time set swap.

**`fileops` is one channel that is an RPC session**, not a set of control
messages. Control frames are JSON and explicitly not flow-controlled, so a
40 MB push would arrive base64-inflated and sit in front of every keystroke and
metrics sample with nothing to throttle it; a channel per read is worse, since a
pipelined transfer keeps dozens of requests in flight.
Instead `OpenFileOps` carries length-prefixed records inside the channel's own
credit window — JSON for metadata, raw bytes appended for a read or write
payload — which keeps agent-proto's "JSON for control, raw for bulk" split at
the record level and scopes handles to the channel so they die with it. Three
properties §19 fixes:

1. **Handle-based and offset-addressed** — `open → handle`, read/write at
   offset, `close`. A path-addressed vocabulary cannot express a writer that
   opens once and writes 400 times, and cannot hold `O_APPEND` or
   `fsetstat` semantics at all.
2. **Pipelined: many requests outstanding per channel, replies matched by
   request id and free to complete out of order.** This is the throughput
   decision. Serialised against the measured 59–111 ms round trip, a transfer
   would deliver under 1 MB/s where the raw channel does 80.
3. **A full filesystem vocabulary, in vmlab's spelling** —
   `open/close/read/write/stat/lstat/fstat/setstat/opendir/readdir/mkdir/rmdir/remove/rename/install/realpath`.
   If directory iteration or an entry's metadata lookup fails, `readdir`
   reports the error on this and subsequent reads of the handle. The caller
   must reopen the directory to start a fresh listing.
   A `setstat` timestamp update works on directories and read-only files
   when the session may change their timestamps. Only resizing requires
   permission to write file data.
   A tidier abstraction discovers at implementation time that it cannot
   express `realpath` on a Windows drive letter. Two concrete instances of why
   the vocabulary carries platform detail rather than hiding it:
   **`mkdir` carries a case-sensitivity flag** (§19.6 needs it, and NTFS only
   accepts it while the directory is empty, so it cannot be a later `setstat`),
   and **symlink creation carries the link kind**, because Windows requires
   file-vs-directory at creation and a dangling link does not reveal it.

**One file vocabulary, not two.** The whole-file, path-addressed
`OpenFilePush`/`OpenFilePull` pair and its `file` feature **retire**; `vmlab
cp`, the Jarrah push/pull, tree pushes and provisioning all move
onto `fileops`. Keeping both would hand every future consumer a choice, and the
syncer — the third consumer — needs `stat`, mtimes and offset writes, so it
would straddle them; it would also mean two guest-side write paths on each of
two targets and two sets of Windows path and ACL bugs. The migration is cheap
because tree pushes already walk the tree host-side. Two details stop it being a
silent regression: **`fileops` carries a `digest` request**, preserving the
guest-computed verification that today's transfer offers (and which the syncer
then leans on heavily), and **`mode` moves to `open`/`setstat`**, keeping "Unix
permission bits, ignored on Windows".
Transfer verification follows the final symlink just as `open` does. The
workspace syncer sets `no_follow` on `digest` to refuse a final symlink
and uses `readlink` to hash the link target string (§19.6).

**A file channel that goes silent fails, and says so.** Every request on a
`fileops` channel runs under a **progress watchdog**: once nothing at all has
arrived from the guest for 60 s while a request is outstanding, the call fails
naming the request and the file, and the channel with it — a record stream has
no resynchronisation point, so every later reply on it would be suspect. The
budget is silence, not elapsed time: a transfer that is slow but moving renews
it with every reply, pipelined or not, and `digest` — the one request with no
progress inside it — gets a budget that grows with the file (60 s plus the
length at 2 MiB/s). The agent's half of the same rule: a **port connection
reset** (the Windows adapter abandons a port write that pends 15 s and reopens
the port) loses bytes the host cannot account for, so the agent fails every
open channel with an error the host receives by id, and its port writer offers
a refused frame again rather than dropping it. Before both, a frame lost on
such a reset left `vmlab cp` waiting forever with nothing logged on either
side.

**`watch` reports paths, not events** — and that single move dissolves the
platform-divergence problem. The agent holds a **coalescing set of dirty paths**
that the host drains; a drained record is the path plus its **current stat**
(`kind`, `size`, `mtime`), or a tombstone if the path is gone — byte-identical
to the record the reconciliation stat-walk emits, so one vocabulary serves both
and **no platform event kind ever crosses the seam**. `inotify` and
`ReadDirectoryChangesW` disagreeing on renames, on in-place same-size writes and
on whether a directory delete implies its children therefore never becomes a
vocabulary problem. Per-event kinds are not a rejected option but an
*incoherent* one: a path created, modified and deleted inside one drain window
has no single kind, because coalescing has already destroyed it.

A pushed stream was rejected because its back-pressure converts directly into
`IN_Q_OVERFLOW` — under a `cargo build` the guest generates faster than the
credit window drains, the agent blocks, and its internal queue overflows. A set
turns an unbounded push into a bounded pull: a compiler writing one file 400
times is one entry. Latency is paid for by a single **`Dirty` nudge** on the
empty → non-empty transition, so the host drains immediately when idle and
batches naturally under load, and a build burst sends exactly one.

`OpenWatch { id, path, prune }` opens a **data channel** of length-prefixed JSON
records — `Dirty` (agent→host, unsolicited), `Drain` (host→agent, swapping the
set out atomically), `Batch` (the stat records) and `Rescan` (§19.6's overflow
value, replacing the batch). Three properties: a **data channel for
back-pressure, not tidiness** (a 30 000-path batch is megabytes of JSON, and on
the unflow-controlled control channel it would sit in front of every keystroke);
**no request id**, because at most one `Drain` is outstanding and a field that is
always the same value invites someone to build pipelining on it that set-swap
semantics cannot support; and **no batch ack**, because a dropped channel already
implies a stat-walk, so the loss self-heals through a path that has to exist
anyway. The watch root vanishing fails the channel **by name** rather than
degrading to `Rescan`, so the resulting halt can say *the workspace directory is
gone* instead of *the guest deleted 4 000 files*.
When Linux reports an unmount inside the guest workspace, the agent fails
the channel so the host reopens watches on the exposed tree and treats
missing paths as unwitnessed during the stat-walk (§19.6).

**Identity rides per-open and self-contained.** Every channel-opening message
that touches a user's resources carries an optional `logon { user, secret,
elevated }`; absent means the agent identity. The host resolves label → triple,
and the agent's cache stays a pure internal optimisation. A `logon_id` handshake
was rejected: it puts a resource's lifetime on the host, and after a snapshot
restore both sides discard channel state on the re-handshake, so the host would
hold a reference the agent has forgotten. With a self-contained open a
re-handshake costs nothing and §19.2's lifetime rules stay inside the agent. The
secret crossing repeatedly is a non-cost — it is a pipe on the same host, and
the secret is in the lab file in plaintext already.

It is carried by `OpenTerminal`, `OpenExec`, `OpenFileOps` and `OpenTail` —
§19.2's "everything a person invokes" — and **two opens never carry it**, each
for a stated reason so neither reads as an oversight: `OpenEventLog` (the Windows event log is
machine-scoped and its ACLs assume an administrator, so an ordinary login would
get a silently empty Security channel — a stated agent-identity read beats a
quiet empty one), and `OpenWatch` (a watcher *observes*; it produces none of the
developer's files, so §19.2's rule puts it on the agent identity — see §19.6 for
the reciprocal that creates).

One message is added in the guest→host direction and it is deliberately **not** a
channel open, so ADR-0013's invariant is untouched: **an agent→host `Eof`**.
The protocol has a host→guest EOF but no reverse one — the guest can only end a
stream by exiting or closing. It gives `exec` a clean EOF once both output pipes
are drained, so a consumer that wants only the output need not wait for
`Exited` to learn it is complete.

### 19.6 The workspace

**The workspace is a guest-local working copy on the machine's own disk; the
host directory is canonical; a vmlab-integrated syncer keeps them in step**
(ADR-0014).

**Workspace content requires a trusted writer.** Set `@dev(workspace = …)`
only when you trust the guest and everything that can write its copy as much
as you trust someone editing the host checkout directly. A bare `@dev`
grants no sync access. The syncer must confine its own host operations to
the workspace and validate guest input even when sync is enabled. It does
not sanitize content for later use by host tools.

In particular, `.git/config` and `.git/hooks/` follow the ordinary two-way
sync rules. A later host Git command can run guest-supplied code as the
developer. The syncer copies symlink targets verbatim, including absolute
paths and relative paths containing `..`. It installs the link itself without
following it. A host tool following that link can read or change files
outside the workspace with the host user's permissions.

Neither obvious option survives. A host directory **shared in** cannot carry a
watched source tree at all: host-side edits do not reach `ReadDirectoryChangesW`
over virtiofs (no released virtio-win pushes the notification, and the merged
one polls every 3 s, watches only already-open handles and reports one
undifferentiated `MODIFIED`), and they do not reach a recursive
`SMB2_WATCH_TREE` over Samba (whose inotify backend registers a single
non-recursive watch). Both fail **silently** — the watcher stays armed and quiet
and the language server simply stops re-analysing. Linux guests are no better;
inotify does not fire for host-side virtiofs changes either, blocked at three
independent kernel layers. Beyond notification, virtiofs-on-Windows is a
self-described Tech Preview: case-**sensitive** by default, no alternate data
streams or hard links, a ~1023-character path cap against NTFS's 32 767, and
open tracker issues for `rm -rf` silently failing and for `cargo build` and
`git clone` breakage. Source **guest-side and on its own** fails the other way:
`destroy` is a first-class verb on disposable clones, and a snapshot restore
would roll uncommitted work back with the machine.

Three further mechanisms were designed and rejected, recorded because each is the
obvious next idea. A **lab-scoped workspace disk** — sound, and it would have
delivered rebuild-keeps-your-source, but once the host is canonical the guest
copy need not survive anything, so it lives in the clone; it survives only as a
possible *performance* option. A **vmlab-authored filesystem** (our own FUSE
client, WinFsp on Windows) — right about the mechanism and fatally asymmetric:
Windows works, Linux does not, because the kernel's FUSE notification path
raises no fsnotify events at all, so our daemon could invalidate the guest's
cache and still deliver no event. That buys one guest OS, colliding with *one
contract, every machine kind*, at the cost of §7.5's "largest single engineering
component" a second time, in driver-callback territory, twice. **Agent-injected
events on a share** — genuinely works as a mechanism, and still loses, because
it fixes one of the three findings above: the path cap, the case sensitivity and
the silently-failing `rm -rf` all stand, and *those* are the workload.

**With the host canonical, the snapshot footgun dissolves.** Restore rolls the
machine back and the workspace re-converges from the host; `destroy` takes the
clone and the guest working copy and loses nothing while the two are in step
(§19.6 says what it asks first where they are not). That is `Rebuild Container`'s
promise — *resets everything except your local source* — delivered rather than
traded away. **Snapshots are not a workspace backup**, and §19 says so plainly.

#### Declaration

```
@dev(workspace = "./src", workspace_guest = "C:\\src")
```

The **host path is required**. Use a relative path to an existing subdirectory
of the lab root. Absolute paths, a leading `~` component and any `..` component
are refused. Validation and the lab daemon both resolve symbolic links and
require the result to be strictly below the lab root. The
**guest path is optional**, defaulting from the profile (`C:\src` on Windows,
`/src` on Linux, `/Users/Shared/src` on macOS, whose `/` is the sealed system
volume). It need not exist: the syncer makes it before the watch
opens, and where the default login cannot (`/src` under a root-owned `/`), the
agent identity creates it and hands it to that login — the one write outside
the login, and only of the root itself. **At most one workspace per machine**; additional repos are
ordinary guest-local clones, unsynced. **A workspace stays clear of the lab's
state**, as a share does (§7.5): a host path that holds the lab's state
directory (`.vmlab`) or lies inside it is a validation error, so
`workspace = "."` in a lab root is refused, and the lab daemon starts no syncer
over one however the configuration was built. The argument must **not** be spelled bare
`guest`, and a `workspace {}` child block was rejected for the same reason: that
is `share {}`'s shape, a share is virtiofs/SMB passthrough where a workspace is a
synced local copy, and same-looking syntax for opposite mechanisms is how someone
puts their source in a `share {}` and loses their watchers. **`share {}` stays
exactly as useful as it was** for datasets, installers, artefact drops and
getting build output back to the host; the line is a *watched source tree*.

**Ignore rules are repo-tree-first and not a WCL argument**: a built-in floor,
then the repo's `.gitignore`, then `.vmlabignore` for the delta including
negations. `.gitignore` is the right default source because what you do not want
to sync is almost exactly what you do not commit — both are "reconstructible,
large, or machine-specific" — and `.vmlabignore` covers where *almost* fails,
since gitignored files you *do* want guest-side (`.env`, local certs,
`appsettings.Development.json`) need a `!` negation or the app will not start
and the reason will be invisible. They fail §19.1's third clause: they describe
the contents of a *directory*, so they travel with the repo, and they are
developer-owned — a stale `node_modules` rule must not require editing a
committed `vmlab.wcl` that every other developer shares. The floor holds the
syncer's own scratch names, `.git`'s lock files and `.vmlab` — a lab's state
directory, at any depth — and no rule overrides it: `.vmlabignore` syncs from
the guest, so a rule is something a guest can write.

An ignored path is not *skipped*, it is **guest-owned**. `node_modules` is the
proving case: you do not want it absent guest-side, you want the guest to run its
own install and hold guest-native binaries there, diverging permanently and on
purpose. Neither direction ever touches a guest-owned path, and guest-owned paths
are exactly the ones that do not survive a rebuild — correctly, because they are
reconstructible.

**`.git` syncs bidirectionally.** The deciding fact inverts the usual reasoning:
the guest can stay offline and for a domain lab usually will, so the **host** is
the side with network access and host-side `git fetch`/`pull` is a first-class
operation rather than an edge case. The contention decomposes: `.git` is mostly
immutable and additive — loose objects are content-addressed, packfiles and
indexes write-once — and that majority syncs freely because no two writers ever
produce different content at one path. The conflict surface is the small mutable
set (`index`, `HEAD`, `refs/`, `packed-refs`, `config`, `logs/`), and the rules
are: never sync `*.lock`; **defer** the mutable set while a lock is held on
either side; never auto-merge. The syncer retries after one second, doubling
the delay up to 30 seconds while the deferral persists. Watch events and
explicit flushes can trigger earlier passes. The delay resets when the
lock deferral clears.

**The size guard refuses loudly, per file, before transfer.** It halts on the
offending path, names the file and the rule, and states the two ways out (add an
ignore rule, or raise the cap). Path rules catch what you know the name of; the
guard catches the 4 GB `.vhdx` nobody wrote a rule for, which is why it matters
most on first run in a repo nobody has set up. It fires *before* transfer
because the point is not to spend ten minutes pushing something unwanted, and it
is per-file so the failure never depends on unrelated files and the message can
always name a culprit. Shipping a safety net that failed as silently as the
transports this decision rejected would be a self-inflicted repeat.

#### The agreement point, and what a conflict is

**The developer authors guest-side.** *Canonical* is doing **durability** work,
not authorship work — the host copy is what survives `destroy`, not what anyone
types into. The host-side writer set is small and enumerable: git operations,
occasional host-side tooling, and vmlab's own restore re-seed. **A conflict is
therefore an anomaly, and §19 says so** — which licenses an expensive, loud, safe
policy instead of a winner rule that must be right thousands of times a day.
Treating the two sides as peers with a merge story was rejected: it buys
machinery for a workflow this design argued against, and makes the anomaly —
where work actually gets lost — quieter rather than louder.

The agreement point is a **host-side sync ledger**: one record per relative path
carrying a content digest plus **each side's own** `(size, mtime)` as a
change-detector. It lives in the lab's `.vmlab/`, per (machine, workspace), so
`destroy` wipes it — the guest tree is gone and there is nothing left to have
agreed with. The host flushes the temporary ledger to disk before renaming it
and flushes the containing directory before reporting success. Four properties:

- **Host-side only.** A guest-held copy is exactly the surviving guest-side state
  the workspace disk was retired to eliminate, and it can disagree with the
  host's.
- **Never compare a host mtime to a guest mtime.** Each side's mtime is compared
  only against its own recorded value. A restored guest resumes with a clock
  *behind* the host, so every file it holds would look older — which
  **disqualifies `newest-wins` outright**, before taste enters.
- **Digest is the truth; `(size, mtime)` is a pre-filter.** A same-size in-place
  write can land in the same timestamp tick. A dirty event forces a digest
  check even when both fields match. A watch gap invalidates cached digests
  on the affected side, both sides at startup. A named host directory change
  invalidates its subtree, so the walk can reuse hashes elsewhere.
- **A missing ledger is not a decision.** On first run, or with a wiped `.vmlab/`
  and a live guest, paths whose digests match are adopted as agreed for free and
  paths that differ take the ordinary conflict path. "No ledger means blind
  host→guest seed" is the version that eats a developer's work the one time they
  deleted `.vmlab/` to fix something else.

**Reconciliation is a guest stat-walk, not a Merkle tree.** The guest walks and
reports `(path, kind, size, mtime)`; the **host** applies the ignore set on
receipt and requests a `digest` only for suspects. A Merkle tree was designed and
rejected for a reason worth keeping: comparable subtree roots require the guest
to decide, **for a file it created itself**, whether that file is in the synced
set — and that decision *is* the ignore set. Every partial version leaves build
outputs in the guest's tree and out of the host's, so the roots never match.
Keeping ignore semantics **out of the guest** was worth more than O(depth) root
comparison. The steady state never uses the walk; it is the exception path —
first sync, ledger loss, overflow, post-restore re-converge.

Registration is a different act from filtering, and it *is* pruned. The host
computes a coarse **prune list** — ignored directory prefixes with no negation
reaching below them — and hands it to the agent at `OpenWatch`, which never
registers a watcher under them. A prefix such as `build` from the rule
`build/` still permits reports for a file named `build`. If the entry has
vanished, the agent reports the tombstone so the host can reconcile it.
What forces this is not volume but a resource
fact: `inotify` costs **one watch descriptor per directory** where
`ReadDirectoryChangesW` is a single recursive handle, `max_user_watches` defaults
to 8192, and a `node_modules` tree is routinely tens of thousands of directories
— so an unpruned registration is **silently incomplete** on Linux, the exact
failure class that disqualified the share transports. The distinction that keeps
the rule above intact: **the guest is never asked to decide, it is handed a
list.** The host still owns globs, negations and semantics entirely.

Per path, each side is `unchanged | modified | deleted | replaced-by-other-kind`
relative to the ledger. One side changed → propagate. Both changed → conflict,
with four riders: **both modified with identical content is not a conflict**
(adopt as agreed, transfer nothing — common after a host-side `git checkout`
lands bytes the guest already had); **modified one side / deleted the other is a
conflict, not delete-wins**, because deletion is unrecoverable and the
modification is not yet propagated; **mode-only changes are not conflicts** and
are not synced across kinds, since a bit that cannot be represented on one side
cannot be a disagreement; and **file↔directory replacement is a conflict**.

When pulling a regular file, the syncer creates the host temporary file
with owner read and write access plus the guest's read and execute bits
(`0600 | (mode & 0155)`). A guest without a mode uses `0644`. The host
umask applies at creation, including when replacing an existing file.

#### Windows costs vmlab three actions

Before transfer to Windows, the syncer reports and skips host names containing
a backslash or colon, including the subtree under such a directory. Windows
would interpret them as a path separator or an alternate data stream delimiter.

Each is a precondition of the *mechanism* — a different category from "the
toolchain is the author's `provision {}`" — so vmlab does them rather than
documenting them.

1. **Set the NTFS case-sensitive flag on every directory the syncer creates, at
   creation.** The host (Linux) can hold `Foo.cs` and `foo.cs`; a default Windows
   guest cannot, and letting it happen means the second write silently lands on
   the first. The flag can **only** be set while a directory is empty, which the
   syncer's always is, and inheritance must not be relied on (Microsoft's own
   documentation contradicts itself on it). It also makes the shared
   `.git/config` correct rather than half-wrong: `.git` syncs bidirectionally, so
   `core.ignorecase` crosses the seam as one value for two filesystems, and a
   genuinely case-sensitive guest is what makes one shared value right on both
   sides. **NTFS only** — where the flag cannot be set, a case collision at that
   path becomes a loud refusal. Accepted price, in Microsoft's own words: some
   Win32 tooling that upper/lower-cases filenames breaks inside case-sensitive
   directories. No WCL knob for it — that is surface on speculation, and the
   failure is loud if it bites.
2. **Attempt symlinks, and warn on failure.** The guest being symlink-capable is
   a documented precondition (§19.4); vmlab does not work around it silently.
3. **Set `core.autocrlf = false` in the Windows guest's git config.** Git for
   Windows ships `true`, which would rewrite the whole working tree to CRLF on
   the first guest-side checkout, sync every file back as modified, and — if the
   host touched anything — halt the whole workspace.

**A Windows dev login declared `elevated = false` degrades the workspace in two
named ways: no case-sensitive directories and no symlinks.** Stated once here,
because otherwise both fail at a random path, hours in, looking like a vmlab bug.

#### Policy: halt and surface

**The whole workspace stops, both directions, on one machine.** The objection —
a halted syncer is a stopped dev machine — costs less than it looks, because
edits made during a halt are still one-sided for every file the host did not
touch, so they drain normally on resume rather than compounding.

- **Scope is one machine's workspace.** Not the lab, not other dev machines.
- **The watch keeps running.** Events accumulate; stopping it would guarantee a
  full rescan on resume. The host keeps draining into its own pending set while
  halted, so the guest set stays small and a long halt costs no rescan.
- **Finish the file in flight, then stop.** A torn half-written file is worse
  than one extra completed transfer.
- **Scan then halt, reporting every conflicting path in the batch.** A host-side
  `git pull` collides in *batches*; halting on the first would turn one `pull`
  into thirty resolve-and-resume round trips.
- **No automatic escalation.** Ten conflicts do not become a bigger hammer.

Rejected: **winner rules** (`newest-wins` is unsound above; host-wins destroys
the authoring surface and guest-wins destroys the canonical copy, both silently,
at scale, in a burst) and **conflict copies on disk**. The latter is worth
stating: **the two copies already exist, one per side**, and neither is written
or deleted by a halt — inventing `foo.cs.conflict-host` adds a file the build
sees, `git status` reports, and someone eventually commits.

**`.git` needs no special conflict rule.** A whole-workspace halt has no
granularity to argue about, so its carve-out shrinks back to what it always was —
never sync `*.lock`, defer the mutable set while a lock is held — which is a
**deferral**: a timing rule that clears itself, not a conflict rule.

**Resolution is host-side, necessarily**, and §19 states the reason so nobody
later "fixes" it: ADR-0013's invariant means there is no guest→host control path
at all, so a `vmlab` shim inside the guest could not call back even if one were
shipped. The seam-crossing worry is softer than it looks, because the host copy
is a plain directory on the developer's own workstation — inspecting it is `cd`,
not a remote operation. Only the *guest* copy is behind the seam, which is why a
`diff` that pulls the guest version host-side earns its place. For an explicitly
named path, `diff` reports special files such as FIFOs as unreadable and still
shows the other side. Resolution routes
are per-path `--host` / `--guest`, `--all` for a confirmed batch, and making
both sides identical by hand so the next pass adopts them as agreed.
Every named path must exactly match a halted path or the whole request fails.
Status lists up to 500 paths and reports the omitted count. `--all` previews
that status and requires a `yes` reply on standard input to confirm the
entire batch, including unlisted paths. The daemon checks a digest of the
full ordered list of paths and reasons and refuses a changed batch.

With `--guest`, the syncer hashes an oversize host copy to verify it before
replacement or deletion. The transfer limit still applies to the guest file.
When resolving a conflict by deletion, the syncer uses the current kind of
the entry it removes, even if that kind changed since the last agreement.

**The guest-side signal is a marker file at the workspace root**, listing up to
200 halted paths and the omitted count. The built-in ignore floor keeps the
marker out of sync transfers. From inside the
guest a halt is otherwise *nothing happening* — the file simply stops updating —
which is the silent-divergence failure this section keeps ruling out, on the one
side no control path can reach. A banner at session start was rejected as the
signal because it fires only on a *new* shell, useless to everyone already
working when the halt happened. The marker file's `git status`
noise is a feature: it is the developer noticing.

#### Timing, deletions, durability

**Per-path debounce, both directions** — not a performance tweak: without it the
syncer reads files mid-write (editors write-temp-then-rename, compilers write in
chunks) and a partial read guest→host writes a torn version over the canonical
copy. A guest file discovered by a walk waits for the same quiet period.
If a missing host directory is still settling, its children wait with it.

**Volume warns and continues; it never halts.** The distinction: **the size guard
refuses because a 4 GB `.vhdx` is unwanted work; a build burst is wanted work
that happens to be large.** Halting on volume would let a `cargo build` into an
un-ignored `target/` stop the dev machine. The warning names the path and
suggests a `.vmlabignore` rule. Bursts **de-prioritise, never drop** — a burst
under one subtree must not starve a single save elsewhere, which is the
difference between "slow" and "broken".

**Overflow warns, forces a rescan, and never halts.** Both platforms lose events
whole-tree rather than locally (`IN_Q_OVERFLOW` is queue-wide; a recursive
`ReadDirectoryChangesW` handle signals overflow with a zero-length return), and
the agent's dirty set must be **capped** or a micro-VM's set is an unbounded
allocation. All three sources collapse to a single `Rescan` value replacing the
batch, and the host runs the stat-walk; it never needs to know which fired. The
cap doubles as the batch bound, so a drain never needs pagination. Both ends
limit a batch to 20,000 paths and a 4 MiB budget, charging six bytes per
UTF-8 path byte plus 256 bytes per entry for escaping, metadata and framing.
The host decodes one watch record at a time. A JSON length over 4 MiB or a
batch over budget fails the channel and forces a stat-walk. **The rescan
is a barrier in both directions, not a background task** — this is the
non-obvious half. Between the overflow and the completed walk the host does not
know the guest moved; if it kept propagating host→guest it would see "host
changed, guest unchanged" and overwrite guest work silently, through the ledger,
with no conflict ever raised. That is a **deferral**, not a halt: no developer
action, no resolution.

**The guards on deletion are asymmetric on purpose, because the two sides are not
equally valuable** — the guest is reconstructible and the host is not.
Host→guest deletes are unguarded; a `git checkout` removing 400 files just
removes them. **Guest→host bulk deletes halt** past a threshold expressed as a
proportion with a floor (a fixed count punishes large repos; a bare proportion
lets a ten-file project lose everything). This exists not for deliberate deletion
but for the guest doing something catastrophic and the syncer faithfully
replicating it onto the canonical copy. A single deletion still propagates
immediately; the guard is about mass. **The mass is a deletion's, not a pass's.**
A pass sees only the removals whose events have settled, so an `rm -rf` still
running arrives in parts; counted a pass at a time, each part of half the ledger
or less would go through and shrink the number the next part is measured
against. So the count runs from when the guest starts deleting until it has
deleted nothing for a hold period: what earlier passes carried out is added to
the removals and to the agreement they are a proportion of. And past the floor,
removals still under the proportion are **held, not carried out**, until the
guest has stopped — a deferral, not a halt — so a deletion in progress is judged
whole, before any of it reaches the host. A verb's pass (`flush`, a capture's
pre-flight, `down`) holds nothing: it carries the removals out or halts on them.

**An absence nothing saw is not a deletion** (#190). The mass guard is about
deletions somebody made; this is about a path the guest merely does not hold
when the syncer looks again **after a break in the watch** — a new syncer for a
machine that stopped, or a reopened channel. A guest answers for a write from
its cache, and one stopped hard a moment later comes back without the file, so
the ledger agrees about a path the guest never durably had. Reading that as a
guest-side delete removes the canonical copy of a file nobody deleted. So the
walk after a break never deletes from the host on absence alone, **for any
count**. Every agreement starts *unconfirmed* and is borne out by the first
walk after a break that still finds the path in the guest. An unconfirmed path
found missing is the interrupted transfer: the agreement is dropped and the
path **copied again**. A confirmed one found missing is a **halt on that
path** — `--host` copies it back, `--guest` says it was a deletion — and it
stays withheld, durably and by name in the ledger, on the passes after the
break. An overflow is not a break: the watch stayed open and the guest stayed
up, so the walk it forces reads a missing path as the deletion it is.

**Renames are delete + create at the ledger level.** The two platforms disagree
on rename events, so a syncer that *depends* on one forks by platform, which
*one mechanism, every machine kind* forbids. Delete+create needs no rename event
at all. The cost — retransferring a renamed 200 MB file — is recoverable by
digest, where a delete/create pair matching content the other side already holds
may be satisfied with a local rename: **permitted, not required**. **A directory
delete expands via the ledger**, not the event stream: the platforms disagree on
whether children are reported, the ledger knows exactly what was agreed to be
there, and anything else in that directory was guest-created and unsynced anyway.

**Every apply is temp-name-then-rename**, both directions, with the temp in the
**same directory** as its target to avoid cross-volume copies. On Windows
the temp inherits the case-sensitivity flag set at
`mkdir`. The ignore floor excludes these names from sync.
The `install` operation refuses to replace an unexpected arrival. For a
replacement it exchanges the names and the syncer verifies the displaced
entry against the plan. Linux exchanges atomically. Windows parks the old
entry and uses non-overwriting moves, so the name can briefly be absent.
On mismatch the syncer restores the edit and reports failure. If another
save prevents recovery, it retains the displaced entry under a unique
ignored name and reports the path. An interrupted exchange can also leave
such an entry. Agents without `install` must be updated for workspace sync.
**The ledger records agreement only after the rename**, never after the last
write: otherwise a crash between the two leaves the ledger claiming agreement on
a file that was never placed, the next pass concludes "unchanged", and the
divergence is permanent and silent. **Resume is re-transfer, not offset-resume** —
the source may have changed while the channel was down and there is no cheap way
to know which prefix is still valid.

**Symlinks sync verbatim and are never followed.** Never-follow is the
load-bearing half: a link pointing at `/` that the syncer follows walks the
entire host filesystem into the guest. The target string is content, recorded in
the ledger like any other, and vmlab does **not** translate targets across the
seam — a link to `/usr/lib/foo` lands verbatim on Windows and dangles, which is
correct under §19.8's line that vmlab moves bytes it is told to move and never
interprets them. **Special files are skipped loudly** — FIFOs, sockets, device
nodes, and Windows reparse points that are not symlinks. A build leaving a
`.sock` in the tree is normal and must not stop a dev machine; omitting it
silently is the failure mode this section keeps rejecting. They never enter the
ledger, so they cannot produce a phantom conflict.

**The reciprocal of `OpenWatch` running as the agent identity** (§19.5): the
watch is a *superset* of what the login can read, so a drained path the login
cannot open fails at digest-or-read time. That is a **loud, named skip**, the
same treatment special files get, and explicitly **not** a halt — a build leaving
a root-owned artefact in the tree must not stop the dev machine. The alternative
is worse: as the login, a directory the login cannot traverse would be *silently
unwatched*, a subtree that quietly stops syncing.

#### Snapshots, ignore changes, two machines

**Restore brackets the syncer.** A restore rewinds the guest by 500 files at
once, which a naive bidirectional syncer cannot distinguish from *the developer
having edited 500 files* — and it would propagate them to the host, overwriting
canonical work with old versions, silently. **vmlab performs the restore**, so it
can bracket: guest state for that tree is discarded and the tree re-converges
host→guest. This is the argument that the syncer must be **vmlab-integrated**
rather than a generic tool wrapped; an off-the-shelf syncer cannot know a rewind
happened.

Re-convergence is a **host-only, digest-based reconcile**. The guarantee is
directional — nothing flows guest→host, so old guest state cannot come back. The
guest tree is walked for the sole purpose of deciding what to overwrite and
delete: overwrite anything differing from host truth, delete anything the ledger
does not hold, transfer nothing else. The size guard still limits host files
sent to the guest. A restored guest file above the cap is hashed in place
for verified removal or replacement, so raising the cap later cannot import
the discarded copy. The guest is **inspected, never believed**;
it contributes nothing to the ledger. **It must compare by digest**, stated
rather than left implicit because the cheap mtime version looks correct and
silently keeps exactly the state the reconcile exists to destroy — a restored
guest's clock runs behind the host, so a same-size in-place write compares
identical on `(size, mtime)`. A literal wipe-and-re-transfer trivially satisfies
the guarantee and remains legal; it is not required. **The re-seed completes
before the watch re-opens**, or the syncer's own writes fill the fresh dirty set
with tens of thousands of self-inflicted paths. The guest runs while the re-seed
does, and a restore of an online snapshot resumes its processes, so **the first
pass under the re-opened watch lists the guest tree by name**: a file the guest
made after the re-seed read its directory is in no dirty set, and the listing is
what finds it. It is not the stat-walk — the ledger the re-seed wrote vouches
for what it placed, so nothing is hashed again — and until that pass completes
no flush is answered, so a capture or a `destroy` cannot go ahead over the file.

**A pre-flight flush brackets capture as well as restore.** If the guest has
unsynced work — channel down, sync paused, guest writing faster than it drains —
**halt and surface**. Flushing before capture also makes the snapshot coherent
with the host tree, so restoring it lands somewhere meaningful rather than
mid-transfer. `snapshot restore` needs an **explicit discard flag**, because
restore discards the guest side by design and would silently destroy the guest
copy of every conflicted path — but refusing outright is obstruction, since
wanting to throw the guest away is frequently *why* you restore. `capture`
refuses with no escape. That includes a guest too slow to answer the flush:
when the guest's watch has not reported within the flush's bound, its latest
writes are unknown, so the capture refuses and says so rather than freezing a
tree without them. The discard flag does not apply to capture.
Unless discard was requested, restore checks the guest watch again at
suspension and refuses a late save or lost watch coverage. Reload waits
until restore has put the syncer back. The final drain is the cutoff for
guest edits. It does not freeze guest processes.

**A stop takes a last pass, and `destroy` asks first.** `down` stops a machine's
syncer ahead of the machine, so the syncer takes a last pass while the guest
still answers and carries what it can. What that pass cannot carry — a failed
transfer, a path behind a `.git` lock, a halt, a guest that did not answer — is
known only to the syncer that is going away, so the stop writes it on the
ledger. A forced `down` does not wait on the guest: it takes no last pass, and
its record says that. A restore of the stopped machine refuses on that record as
it refuses on a recorded halt, and the discard flag answers it. The next syncer
to complete a pass clears the record, because its own report is the answer from
then on. `destroy` deletes the guest working copy, which loses nothing only while
the two copies are in step: a running workspace gets a last pass, a stopped one
answers from its ledger, and where guest work the host has not taken is left, or
could be, `destroy`, `vm destroy`, `container destroy` and `lab destroy` refuse
by name. The same `--discard-guest-changes` flag says to lose it. A workspace
that owes a re-seed is not refused: its guest tree is rewritten from the host.
Per-machine destroy removes the ledger before deleting disks and fails if
an existing ledger cannot be removed. A change to either workspace root
starts a fresh agreement only after any halt, outstanding stop record or
owed re-seed has cleared. Until then sync stops and preserves the old ledger.
An unavailable host directory prevents sync from starting. Capture and
destroy still check the ledger. Restore and worktree clone still record
the re-seed against the declared host path, resolving existing ancestors.

**There is no resync token, and it costs nothing**, because the list of
stat-walk triggers — first sync, ledger loss, overflow, post-restore
re-converge — **is exactly the list of watch discontinuities**. There is no fifth
case, so a token would be surface with no consumer. Two routes re-establish
agreement rather than one: an agent restart or channel blip takes the
**stat-walk** (the guest kept running and may have changed underneath us), while
a snapshot restore takes the **bracket's re-seed with no walk** (vmlab already
knows what is in that tree).

**When the ignore rules change** — they live *in the tree* and are
developer-owned, so they change under the syncer. **Leaving scope is free**: a
newly guest-owned path leaves the ledger, both copies stay, neither side is
touched again. **Entering scope is a conflict**: no agreement point exists and
both sides may hold content, so un-ignoring a populated directory halts with
every file in it named. That is correct for the case that actually matters — the
files most likely to be un-ignored are `.env`, local certs and
`appsettings.Development.json`, where the two sides differing is the *normal*
situation and picking a winner silently overwrites a working local config with a
stale one. Even a 30 000-file halt takes one confirmed `--all`.
**The ignore rules' own digest is part of the ledger**, so the halt can say
*these conflict because you just changed the rules*. This is also what keeps the
prune list correct across a rules change, for free: entering scope is already a
halt, which forces a rescan, so re-registration rides an event that exists.

**Two dev machines may share one host workspace** — same source, built on a
Windows member and a Linux container side by side. Allowed because of the
topology rather than by luck: **the host is a hub, not a peer.** Each machine has
its own ledger against the host, so there is never a guest↔guest comparison; an
edit on A lands host-side and B then sees the ordinary one-side-changed case. The
halt message **names the machine** whose push it is conflicting with, and there
is **one halt per machine** — A halting on its own divergence must not stop B.

**Guest-side git is a target workflow, not a tolerated edge case.** A coding
agent working in the dev machine commits, branches and diffs constantly and has
no host shell to do it from, so `.git` is a hot bidirectional path and the lock
deferral is load-bearing rather than defensive. Running git on both sides at once
remains a documented way to reach a halt, which behaves correctly there — both
copies survive. **Line-ending policy belongs in each side's *global* git config,
never the repo's**, because the home directory is guest-local and `.git/config`
is shared: the thing that must differ per side goes in the one place that is not
synced. `.gitattributes` is the documented escape for genuine CRLF needs. **The
syncer translates nothing** — bytes cross verbatim and git does all normalisation
on both sides, from settings that now agree.

### 19.7 The verb surface

**`vmlab dev` holds only what is meaningless for a machine that is not `@dev`.**
That rule — *a verb earns the `dev` noun only if it is meaningless for an
unmarked machine* — decides the whole surface, and it matches how §12's table
already sorts: the reach-into-a-guest verbs (`exec`, `shell`, `cp`) are top
level and work on any machine, while `vmlab machine` carries only capabilities,
stats and agent repair.

**Under `vmlab dev`:**

| Verb | Why it earns the noun |
|---|---|
| `vmlab dev sync status \| flush \| diff \| resolve` | The workspace exists only for a dev machine. `status` carries the halted-path list, volume warnings, overflow/rescan symptoms and loudly-skipped special files; `resolve` takes per-path `--host`/`--guest` or `--all`; `diff` pulls the guest copy host-side; `flush` is nearly free, since bracketing snapshot capture and restore already requires the machinery. |

**Two verbs deliberately not added.** There is **no `dev list` or `dev status`**:
lab status is a typed projection (ADR-0004) and a dev machine is a machine, so
the projection **widens** to carry `dev` and `vmlab status` shows it, rather
than standing up a second status verb reporting on a subset of machines. And
there is **no `rebuild` verb** in either spelling: `vmlab vm destroy <m>` (or
`vmlab container destroy`) followed by `vmlab up <m>` already *is* re-clone plus
re-provision, and §19.6 means the workspace survives it. A `rebuild` verb's only job
would be to hide which of three operations it performed, and that hiding is
actively dangerous — a domain member rotates its computer-account password
roughly monthly, so a `rebuild` that quietly chose snapshot-revert would hand
back a machine that boots and cannot authenticate. **§19 states the equivalence
— *`Rebuild Container` is `destroy` + `up`, and your workspace survives it* —
and adds no verb.**

**The workspace syncer is tied to no shell's lifetime.** It is lab-daemon-owned
and starts after provisioning (§19.2); no `vmlab shell` or `vmlab exec` starts
it, so closing one stops nothing.

**Which machine a `dev sync` verb acts on**, resolved when none was named: an
explicit argument → `VMLAB_DEV_MACHINE` → the lab's default dev machine
(`@dev(default = true)`, else a lone `@dev` machine) → otherwise **error,
listing the candidates**. Never guess. Every rung is checked rather than
trusted: a rung naming a machine this lab does not offer is an error at that
rung, never a fall through to the next. `VMLAB_DEV_MACHINE` is the
per-developer rung, which a committed `vmlab.wcl` structurally cannot express.

**What this costs the wire (ADR-0007): two new lab commands**, the syncer's
`status` and `flush`. Dev-ness in `vmlab status` is a projection widening, not a
command. **Sync-conflict resolution is CLI-only**, because ADR-0013 leaves no
guest→host control path to offer it from.

### 19.8 Provisioning into the dev login's home

**Per-user content lives in a home directory, and a domain user's home does not
exist at build time.** Tools, plugins and settings that belong to the developer
rather than to the machine land under a per-user home. A template is
lab-independent, so a *domain* user's profile cannot exist when it is built; it
is created on first logon by `LoadUserProfileW` (§19.2).

**The durable home is the *declaration*.** Content in the guest home sits
outside the workspace, so it survives reboot, `down`/`up`, and restore to a
snapshot taken after it was placed; it dies on a per-machine `destroy` + `up` and
on restore to a snapshot from before. Both declared placements re-apply across a
rebuild — a template build because the clone is re-made from it, a lab
`provision {}` because a fresh clone boots first-boot again. Only hand-install
does not:

> **Bake what the lab needs every developer to have; hand-install what you
> personally want today, and expect to redo it after a rebuild.**

A **per-machine durable home overlay** was rejected: it reintroduces exactly the
surviving guest-side state §19.6 retired the workspace disk to eliminate, and
for *less* reason, since unlike source, declared content has a canonical durable
home already.

**One guarantee §19 states, because nobody would infer it:**

> A `provision {}` step can address the dev login's home directory **before that
> user has ever logged on.**

§19.2's precedence makes it true — a provision script takes a handle carrying
the login with `m.as_login(label)` (or `m.as_account(user, password)`), vmlab
mints that logon, `LoadUserProfileW` creates the profile, and every call on the
handle — exec, file push, terminal — lands in the real dev user's home. It is
written down because §19.2's headline is "everything vmlab does on its own
behalf keeps the agent identity", which makes "provision runs as SYSTEM, full
stop" the natural implementation — and then the Windows domain case silently
fails. There is nothing to check statically, so it adds no §5.1 rule.

**`provision {}`, never `playbook {}`.** A playbook runs config-weave in-guest
with no user parameter and has no rung on the precedence ladder. That is not a
total block, which is what makes it dangerous: the agent identity *can* write
into a profile directory that already exists, but cannot create one or set
ownership — so a playbook half-works on an existing profile and fails on a fresh
domain user, which is the first-run case. The rule generalises:

> **Anything that must land as the developer rather than as the machine belongs
> in `provision {}`.**

Which is the same rule §19.2 drew when it carved out the workspace syncer.
Giving `playbook {}` a `login` field was rejected as surface added on
speculation — nothing in §19 needs it, and it is an ordinary later feature
request rather than a §19 decision.

**Personal config is the developer's and needs no decision.** A `dotfiles`
argument is already dead by §19.1's third clause, and devcontainers itself puts
dotfiles in a *client* setting rather than in `devcontainer.json`. `vmlab cp`
already carries it as the developer's login, with nothing built.

The line that keeps all of this from sliding into a feature:

> **vmlab moves bytes it is told to move and never interprets them.** `media {}`
> does not know a plugin bundle from a driver bundle; `provision {}` does not
> know one installer command from another.

### 19.9 Non-goals

- **Being a security boundary** between the developer and the guest (§1.2).
- **Consuming `devcontainer.json`.** Deriving a lab from an existing devcontainer
  definition is a separate effort in the other direction.
- **An editor plugin presenting sync state.** §19.6 leaves it somewhere to read
  — the marker file and `dev sync status` — and building it is a separate effort.
- **A `rebuild` verb**, for the reasons in §19.7.

---

## 20. Shared apps

A **shared app** is one guest program whose windows appear on the host's own
desktop, beside the host's windows, with no VNC console in between. `vmlab app
run lab/win11 -- notepad.exe` opens Notepad as a host window. Closing it ends
the session.

vmlab carries a guest family's own window protocol where the family has a
usable one, and writes one window transport of its own for the family that has
none (ADR-0016 and its amendment). A Linux guest's waypipe or X11 bytes ride
the agent channel (§7.4). A Windows guest's windows are captured in its
console session and travel through vmlab-hv's window device, the **console
path** (`hv/docs/plans/apps-console/DESIGN.md`). No guest NIC is involved, so
a shared app works on a machine with no network at all.

### 20.1 Which protocol carries the windows

The guest family and the host session pick the protocol:

| Guest | Host session | Protocol | Guest needs | Host needs |
|---|---|---|---|---|
| Linux | Wayland | waypipe | `waypipe` on the login's `PATH` | `waypipe` and Bubblewrap (`bwrap`) |
| Linux | Wayland, host without waypipe | X11, through Xwayland | nothing | Xwayland (`DISPLAY` set) |
| Linux | Wayland, guest without waypipe, `app_x11_fallback = true` | X11, through Xwayland | nothing | Xwayland (`DISPLAY` set) |
| Linux | X11 | X11 | nothing | the X server |
| Windows | Wayland or X11 | console | Windows 11 or Server 2022 on vmlab-hv, the window device, Secure Boot off, a user logged on at the console | `vmlab-hv-viewer` |

The CLI reads the host session from its own environment. `WAYLAND_DISPLAY` set
means Wayland, otherwise `DISPLAY` set means X11, otherwise `app run` refuses
with *"no graphical session: neither WAYLAND_DISPLAY nor DISPLAY is set"*.
For X11, `host/unix:N` selects the same local socket as `:N`, including
when a screen number follows the display number. `host:N` uses TCP.
`--via waypipe|x11|console` overrides the choice. A choice the guest family
cannot serve is refused by name, for example `--via console` on a Linux guest.
A macOS guest (§5.3) has no protocol, so `app run` refuses it by name before
it looks at the host session.

The fallback from waypipe to X11 is the only automatic one. It happens when
the host has no `waypipe` and has `DISPLAY` set. The CLI says it fell back,
and why, on stderr. With no `DISPLAY` to fall back to, it refuses and names
the missing `waypipe`.

A guest with no `waypipe` for the login is a different case, because the
guest answers that question and X11 is the transport that opens the host's X
server to it (§1.2). The CLI falls back on the guest's answer only when the
host config sets `app_x11_fallback = true` (default `false`). Without the
setting it refuses, names the missing `waypipe`, and names the two ways to
X11: `--via x11` and the setting.

A Windows guest has the console path only. A `windows-11` or `windows-server`
VM on q35 with Secure Boot off has the window device by default (§5.2), and
`window_device = false` turns it off. A Windows guest without the device, or a
host without `vmlab-hv-viewer`, is refused by name, with no fallback. RDP
RemoteApp, which earlier releases used, is removed.

Each protocol keeps its own costs. X11 has no compression and no shared
memory, so a busy app is slower than under waypipe, and an app with no X11
backend does not run under it at all. The console path copies each window's
pixels once per frame in the guest.

### 20.2 Identity

A shared app from a Linux guest runs as a declared login, resolved exactly as
for `exec` and `shell` (§19.2): `--user`/`--password`, else the machine's
default login, else the agent identity.

A console app runs as the user logged on at the guest's console, with that
user's token, as the clipboard helper does. That user is normally the default
login, logged on at boot by `autologon = true` on its `login {}` (§19.2).
`--user` may only name that account. Another one is refused, and the refusal
names who is logged on. Nobody at the console is refused with the fix: set
`autologon = true` on the default login and run `vmlab up`.

### 20.3 Session shape

The host end of every protocol runs in the CLI process, because only a process
started in the user's desktop session can reach the compositor or X server. The
lab daemon stays headless (§11). It opens the agent session and exposes unix
sockets to the CLI (`machine.app_open`, `docs/protocol.md`): for waypipe and
X11, a control socket carrying the session's records and a connection socket
where each accepted connection becomes one transport connection of the
protocol. The CLI ends a waypipe or X11 session if a new announcement would
take it over 64 concurrent connections, including those still opening.
The daemon independently limits each session to 64 concurrent connections
and drops excess refusal notices when 64 are queued.

On the agent, `open_app` sets up the guest end and `open_app_conn` carries one
connection (`guest/agent-proto/src/app.rs`):

- **waypipe.** The agent listens on a private unix socket and starts
  `waypipe --socket <it> server -- <argv>` as the login. Each connection waypipe
  makes is parked and announced to the host, which adopts it with
  `open_app_conn` and splices it to `waypipe client` on the host.
  The CLI runs the client with `--no-gpu` under Bubblewrap in separate
  namespaces with a clean environment, read-only system files and executable,
  the selected compositor socket and a writable private session directory.
  Sandbox startup failure ends the session without retrying outside the
  sandbox or switching to X11.
- **X11.** The agent claims the first free display from `:10` up, listening on
  both its abstract and its path socket, and writes an Xauthority file holding
  a cookie the CLI minted for this session. It starts the program as the login
  with `DISPLAY` and `XAUTHORITY` set. Each X client connection is parked,
  announced and adopted like waypipe's. On the host, the CLI checks the
  connection's cookie and swaps in the real cookie of the host's display before
  splicing it to the host X server. The CLI drops a connection immediately
  on a wrong cookie. The guest has 30 seconds to send the full setup,
  including authorization.
- **console.** The agent starts the program in the console session inside a
  job. Its capture helper in that session copies each top-level window of the
  job into a slot of the window device. vmlab-hv serves each slot as a surface
  on the machine's display socket, and the CLI starts `vmlab-hv-viewer` in app
  mode on the session's control socket and the display socket. The viewer
  opens one host window per guest window. Pixels never cross the agent channel
  or the lab daemon. The control socket carries the window records to the
  viewer and its focus, raise, close, resize and file-drop requests to the
  guest. A console session has no transport connection, so it opens no
  `open_app_conn`. A Windows template's build stages the Red Hat IVSHMEM
  driver in the guest's driver store from the bootstrap ISO, so its clones
  bind the window device to it at their first boot. The first console session
  of a machine without the driver, an older image's, installs it, as
  `vmlab machine install-window-driver` does, and opens again. `app run --clipboard` hands the viewer the lab daemon's
  socket and shares the clipboard both ways for that session; without it the
  guest neither reads nor sets it. `vmlab console` keeps showing the whole
  desktop, with the app windows on it.

Waypipe runs with `--compress lz4` on both ends, because a client and server
that disagree on compression refuse each other.

Protocol diagnostics stay separate from application output. Waypipe's own
logs are hidden unless `vmlab app run --verbose`, while the program's output,
including stderr, remains visible. New agents advertise the log split; older
agents keep their existing mixed output. `--detach` preserves this choice.

A session ends when the program exits, and `app run` exits with its code. A
console session ends when every process of its job has ended. Interrupting
`app run` closes the session, which kills the guest program and, for a console
session, every process of its job. `--detach` hands the session to a helper
process in its own session, like the VNC bridge (§11), and returns at once.
The command confirms that the helper started and prints a path in the
private runtime directory. The helper writes its final error there if
the session fails. It does not record the guest program's output.

A container machine (§18) shares apps like any Linux guest. Its sockets live
inside the container's root filesystem, where the program can reach them.

### 20.4 Configuration

The host config (`config.wcl`, like `viewer` in §11 and `ffmpeg` in §11.1)
can name the host-side binaries: `waypipe` for the waypipe client, and
`vmlab_hv_viewer` for the viewer of a console session. Unset, the CLI finds
`waypipe` on `PATH`, and the viewer beside `vmlab_hv`, then in vmlab's own
install (§4), then on `PATH`. The
lab file needs nothing beyond the window device a Windows VM has by default.
Sharing an app is a CLI act on a running machine, not a declaration.

### 20.5 Non-goals

- **A Jarrah surface.** Scripts run inside the headless lab daemon, which has
  no desktop to put a window on.
- **Audio, USB and printer redirection.** The window protocols can carry some
  of these, and vmlab does not turn them on.
- **RDP RemoteApp.** Removed by the console path (apps console AC12).
- **Host launcher entries** (`.desktop` files) for guest apps.
- **macOS guests and hosts.**

## 21. Worktree labs

A **worktree lab** is a lab instance (§3.2) in a linked git worktree whose
machines start from a **freeze** of the main checkout's lab, not from their
templates. Provisioning a lab can take hours. A worktree lab skips it: each
machine is a linked clone of the main lab's disk at a named snapshot, and it
carries on as if it had just been restored from that snapshot. The main lab
keeps running while worktree labs come and go, and no lab in the family can
reach another (§21.4). ADR-0019 records the decision.

Nothing in `vmlab.wcl` declares a freeze. It is working data, kept in the main
checkout's `.vmlab/`, so a branch can never commit or carry one.

### 21.1 Freezing the main lab

`vmlab worktree freeze <snapshot>` runs in the main checkout. It needs the lab
stopped and an **offline** snapshot named `<snapshot>` on every machine. An
online snapshot's memory holds the main lab's leases and agent sessions, and a
cold boot from its disk alone is a power cut, so freeze refuses one. For each
disk of each machine (a VM's `disk0.qcow2` and `disk-<name>.qcow2`, a
container's `scratch.qcow2`), the freeze:

1. takes a temporary internal snapshot of the disk's current state;
2. applies `<snapshot>` (`qemu-img snapshot -a`);
3. moves the file to `.vmlab/freeze/<n>/<machine>/` and makes it read-only;
4. writes the main lab's new disk as an overlay holding the current state:
   `qemu-img convert -l snapshot.name=<temporary> -B <frozen file> -F qcow2`.
   The default `vmlab-disk` converter publishes the completed overlay by
   atomic rename, so a failed conversion leaves the destination unchanged.
5. deletes the temporary snapshot.

The main lab therefore keeps the exact state it had, and the frozen file's
current state is `<snapshot>`. The freeze also copies each machine's
`OVMF_VARS.fd`, `tpm-state`, key bags' state (`sep-state`, macOS 27), `sep-session` and pinned TSC frequency (`tsc-hz`, §5.2), the
lab's named volumes, and each machine's record from `.vmlab/state.json` into `.vmlab/freeze/<n>/`. It then writes
`.vmlab/worktree.json`, naming generation `<n>` and `<snapshot>`. A freeze is
all or nothing: a failure on any disk leaves every machine as it was.

**Freezing again** freezes the main lab's current overlays the same way, as
generation `n+1` backed by generation `n`, and points `worktree.json` at it.
Worktree labs already built keep the generation they were cloned from. A
generation stays on disk while any disk backs onto it.

`vmlab worktree status`, in the main checkout or a worktree, lists each
generation, its snapshot, and the worktrees whose disks back onto it.

### 21.2 Worktree labs

In a linked worktree, `up` reads the main checkout's `.vmlab/worktree.json`.
The main checkout is found through the worktree's `.git` file and the common
git directory, without the git binary, and its `.vmlab/` through the same rule
as any lab's working data (§4). With no `worktree.json` the worktree lab
behaves exactly as without this section. With one, `up` builds each machine
that has no disk yet from the newest generation when the machine is in the
freeze and its template or image reference matches the one it was frozen
under. Every other machine (new in this branch, or with a changed reference) is
built from its template as usual. A machine already built, before or after the
freeze, keeps its disk until `vmlab destroy` or `vmlab vm destroy`.

Building a machine from the freeze:

- creates an overlay in the worktree's own `.vmlab/vms/<machine>/` for each
  frozen disk, backed by the frozen file by absolute path;
- copies the machine's `OVMF_VARS.fd`, `tpm-state`, `sep-state`, `sep-session`, `tsc-hz`, and state record: its
  **MACs** unchanged, its first-boot marker, a container's image pin, and the
  record of `<snapshot>`;
- copies the lab's named volumes on first build, with `cp --reflink=auto`;
- writes the generation to `freeze-generation` beside the disks, leaving
  `clone-source` as the template reference so §7.1's check still applies;
- writes an `@dev` machine's workspace ledger with `reseed_owed = true`, so the
  §19.6 re-seed carries the worktree's own tree into the guest before its watch
  opens.

`up` then treats the machine exactly as the main lab's `up` would treat it right
after restoring `<snapshot>`. When `worktree.json` names a generation whose
files are missing, `up` refuses, naming the main checkout, the generation, and
`vmlab worktree freeze` as the fix. It never falls back to the template.

### 21.3 Snapshots and thaw

A freeze turns `<snapshot>` into a **freeze point** in every lab of the family.
`vmlab snapshot restore <snapshot>` in the main lab or a worktree lab replaces
that lab's overlays with empty ones, which is instant and touches no frozen file.
Snapshots taken after the freeze are stored in each lab's overlays and work as
§7.3 says.

The main lab's snapshots taken **before** the freeze are stored in the frozen
files. Restoring or deleting one would write to a file every worktree reads, so
`snapshot list` shows them as locked, and restore and delete refuse, naming
`vmlab worktree thaw`.

`vmlab worktree thaw` runs in the main checkout with the lab stopped. It refuses
while any worktree disk backs onto any generation, naming each worktree and
`vmlab destroy` as the way to release one. Otherwise it commits the main lab's
overlays down the chain (`qemu-img commit`), moves the files back, deletes
`.vmlab/freeze/` and `worktree.json`, and unlocks the earlier snapshots. The main
lab keeps its current state.

### 21.4 Worktree isolation

When `worktree.json` exists, the main lab and every worktree lab built on it run
with **worktree isolation**. Cloned guests share hostnames, MACs, machine-ids
and Windows SIDs, so labs in the family must never share a wire or a route:

- **NAT** (§9.7) refuses every new flow to a host address: `127.0.0.0/8`,
  `0.0.0.0/8`, and every address and broadcast address on a host interface,
  re-read at most once a second so a new interface is covered. It also refuses
  IPv4 multicast (`224.0.0.0/4`) because host listeners can receive it.
  If the interface read fails, NAT refuses all new flows until a read succeeds,
  subject to the same host service exception below. A refused TCP
  connect gets a RST; UDP and ICMP are dropped. The one exception is TCP to
  `127.0.0.1` on a port the segment exposes as a host service, which today is
  only the lab's own `smbd` behind the gateway:445 redirect. The gateway's DNS
  and DHCP never reach NAT. A `redirect {}` onto a host address is refused like
  any other flow, and `up` warns about one.
- **Port forwards** (§9.8, §18 `port {}`) bind `127.0.0.1` instead of `0.0.0.0`.
- **Global segments** (§9.2): a worktree lab's `global = true` segment joins
  `<segment>@<worktree>` instead of `<segment>`. Two lab files of one worktree
  still share it, but no worktree shares it with the main lab or with another
  worktree. A `connect {}` peer is refused in a worktree lab and in a main
  lab with an imported base (§21.8).

A guest in a worktree lab can still reach the internet, and two labs could meet
through an outside service both use. vmlab does not police that.

### 21.5 Guards

While any worktree disk backs onto a generation:

- `vmlab destroy` in the main checkout refuses, naming the worktrees;
- `vmlab lab move` of the main checkout's lab refuses, because worktree overlays
  name the frozen files by absolute path;
- the template store's in-use check (§7.1, ADR-0010) walks every disk's whole
  backing chain, frozen files included, so a template under a freeze cannot be
  removed without `--force`;
- nothing in vmlab writes a frozen file: no snapshot operation, repair or
  `qemu-img amend` opens one read-write.

With no worktree using it, `vmlab destroy` in the main checkout deletes the
freeze and `worktree.json` along with the rest of `.vmlab/`.

### 21.6 Non-goals

- **Live freezing.** The main lab is stopped for the length of a freeze. Every
  later step runs with it up.
- **Clones outside git worktrees.** A lab instance named by `--instance` or
  `VMLAB_INSTANCE` in an ordinary directory is not a worktree lab.
- **Isolation without a freeze.** Instances that are not worktree labs keep
  §3.2's rules, shared global segments included.

### 21.7 Ports in a frozen family

Every lab of a frozen family binds its forwards on `127.0.0.1` (§21.4), so two
labs declaring one fixed `host_port` would collide. Instead each lab of the
family holds a **port slot**, and a fixed port is shifted by it. Automatic
ports (§9.8) are unchanged.

- **Slots.** The main lab is slot 0. A worktree lab takes the lowest free slot
  from 1 up the first time it installs a forward, and keeps it until
  `vmlab destroy` in that worktree. Slots are recorded in the main checkout's
  `.vmlab/worktree-ports.json`, keyed by the git worktree's name, beside every
  fixed port each lab of the family has bound. A freeze records the main lab's
  declared fixed ports in slot 0, so a worktree never takes one while the main
  lab is down. A thaw deletes the file. Every change to it holds an exclusive
  lock on it.
- **The shift.** A fixed port `P` binds `P + slot`. When that port is recorded
  for another lab of the family, or another process holds it, the lab takes
  the next free port above it that is neither. The port a lab gets is recorded
  and asked for first on every later install, so it is stable across restarts.
  The main lab always binds exactly `P`, and fails as today when something
  outside the family holds it. A shift past 65535 fails that forward, naming
  the declared port.
- **Reporting.** `up` prints one line for each shifted forward it installs,
  naming the declared and the bound port. A forward installed after `up`
  returns, once its machine takes a lease, is announced in the lab daemon's log
  and by the `forward.installed` event, which carries `declared_port`. `vmlab status` marks a shifted forward with the
  declared port, and `status --json` carries it as `declared_port` on the
  forward.
- **`vmlab port <machine> <guest-port>[/tcp|/udp]`** prints the host port a
  running machine's forward to that guest port is bound on, and nothing else,
  for scripts. It takes the lab from the working directory, `--instance`, or a
  `lab/machine` reference, as other machine verbs do. `--json` prints the
  forward's status entry. It fails when no installed forward matches, and asks
  for `/tcp` or `/udp` when both do. It reads `status`, so it works for any lab,
  frozen or not.
- Runtime forwards (Jarrah `seg.forward(host_port, …)`) follow the same rule.

Outside a frozen family nothing here applies, and two instances of one lab file
declaring one fixed port still collide (§3.2).

### 21.8 Exporting and importing a frozen worktree base

**Transfer (D1, D5, D6).** In a frozen main checkout, `vmlab worktree export
<archive>` writes only the newest generation's offline freeze point. The main
lab and its worktrees may keep running. To include later work, take a new
offline snapshot and freeze again first. Both export and `vmlab worktree
import <archive>` send an absolute file path to the main lab daemon and
accept `--json`. The user moves the file. There is no registry transport for
bases or built-in encryption. Export stages beside the destination, refuses
an existing path and publishes a complete mode `0600` file with a warning
that it contains the guests' secrets. It refuses `apple-derived` templates
and, in format 1, VMs without a backing template.

**Archive (D2–D4).** A zstd-compressed tar starts with `base.json`. It records
the format, writer version, creation time, declared lab, available git commit,
freeze point, unpacked byte count and volume names. Each machine has a name,
kind, architecture, source, disk names and virtual sizes, and either a pinned
container image digest or a template reference, optional variant and SHA-256
of each template disk in the chain. The final entry, `digests.json`, lists
the paths, sizes and SHA-256 hashes of the preceding files.

Each VM primary disk collapses the frozen generations into one qcow2 delta
over its selected template disk with `template.qcow2` as the backing name.
Extra disks and container scratch disks stand alone. No internal snapshot
or guest RAM travels. The archive carries named volumes, UEFI variables and
boot metadata, TPM state, clone source, first-boot marker and machine records
with their identities and only the freeze point, numbered as generation 1.
It drops pending captures and timed-out runs. It omits live overlays, template
disks, image layers, lab and host configuration, workspace ledgers, port
slots, host TSC pins, logs, sockets and built media.

**Admission (D8).** Import reads the manifest before unpacking. K1 alone
stops the checks early. Otherwise report all detected differences together
and refuse the entire import on any failure.

- **K1** requires a readable format 1 manifest. Identify the writer on an
  unsupported format. A different vmlab version with the same format only
  produces a note naming both versions.
- **K2** requires a stopped main lab without a freeze, machine disks or
  existing named volumes that overlap the archive.
- **K3 and K4** require every archived machine in `vmlab.wcl` with matching
  kind and source, and every archived disk with matching size where specified.
  Report differences with the originating lab and commit when available.
  Additional declared machines build normally on `up`.
- **K5** checks the local template chain under the shared store lock against
  every recorded hash. Identify missing or different templates and how to
  pull or import them. Check container pins offline. A cache miss defers
  the pull by digest to `up`.
- **K6** checks host support for declared machines. `up` checks again with
  hardware inherited from templates.
- **K7** requires space on the lab filesystem for the declared unpacked size.
  Report the required size on refusal.

**Install (D7, D9).** Stage under `.vmlab/`. Accept only expected relative
paths, directories and regular files within the declared size and hard
limits (1 TiB total, 256 GiB per entry, 64 MiB per non-disk machine file,
262,144 entries). **K8** verifies file sizes and hashes against the final
index. Reject damaged archives and discard staging. Verify reduced records,
sources, pins and disk sizes. Refuse external data files and any backing
other than the required VM primary placeholder. Rebind it to the verified
local template path without copying disk data.

Install read-only disks under `.vmlab/freeze/1/` and build the stopped main
lab from them using §21.2, including fresh overlays, copied volumes and a
re-seed owed for each `@dev` workspace. Roll back the install on failure.
Recreate §21.7's slot 0 locally and pin a host TSC on first start where
requested. Linked worktrees clone normally and §21.5 protects the templates.
Set `imported: true` in `worktree.json`. While marked, the main lab refuses
`up` with a global segment's `connect {}` peer. Refreezing retains the mark,
but `worktree status` labels only generation 1 as imported in text and JSON.
Thaw removes the mark with the freeze.

## 22. Hypervisors

Every machine runs on **vmlab-hv**, vmlab's own hypervisor under `hv/`,
driven over its own control protocol. **QEMU**, driven over QMP, was the
other one: since §22.4 it ran no x86 or x86_64 guest, since §22.5 and §22.7
vmlab-hv runs aarch64 and riscv64 guests on its own emulator, and since §22.8
QEMU runs no machine at all. ADR-0021 records the decision; the Hypervisor
seam (ADR-0001, ADR-0020) is what keeps the lifecycle independent of the
adapter, and lets an in-memory one drive it in tests.

**Selection.** A `vm` or `container` block names its hypervisor with
`hypervisor = "qemu" | "vmlab"`, and `"qemu"` is an error since §22.8. One
that names none takes the host config's default for its kind, `host {
hypervisor { container = …  vm = … } }`, which is automatic for both kinds.
Automatic selection is vmlab-hv for every machine, an existing QEMU identity
included, which moves at its next start (§22.3, §22.5, §22.7, §22.8), and
vmlab-hv's refusals are errors. The field is declared on the machine only and
never resolves through template or profile. vmlab finds the binary at the
host config's `vmlab_hv`, else in its own install (§4), else as `vmlab-hv` on
`PATH`; `up` checks it is there before it starts anything. When `vmlab_hv`
names a vmlab-hv of another version, `vmlab doctor` and each start say so.
`vmlab status -v` shows `hypervisor=` on every machine.

**Debug feature.** A running x86 KVM machine whose hypervisor advertises `debug`
supports whole-VM memory reads and writes, hardware watchpoints and execution
breakpoints, register inspection and editing, single-step, memory search, and
dumps. `vmlab debug <machine>` exposes the operations and a loopback-only GDB
Remote Serial Protocol listener for GDB or LLDB. `machine.capabilities` reports
availability. QEMU and emulated architectures do not provide this capability.
The debugger stops all vCPUs for memory and register access. Process selection
by PID is outside its scope. `docs/debug-feature.md` records syntax, limits,
detach behavior, and the distinction between physical and virtual addresses.

**Phases.** vmlab-hv takes machines over a phase at a time, and the host
default for a phase's machines flips only once that phase has passed its gate:

| Phase | Runs | Status |
| --- | --- | --- |
| 1 | Container micro-VMs (§18), x86_64 under KVM | Default for new containers |
| 2a | Modern x86_64 VMs: q35 on SeaBIOS, virtio and AHCI disks, AHCI CD-ROMs, virtio-net, the USB tablet | Selectable |
| 2b | Their display: the native frame protocol (screenshots, vision, input, the recorder) and an RFB server | Selectable |
| 2c | OVMF, secure boot, a TPM, Hyper-V, Windows | Selectable |
| 2d | GPUs (`gpu {}`): virgl and Venus on a host render node | Selectable |
| 2e | virtio-fs shares, served in process, and audio (HDA) | Selectable |
| 2f | Host USB (`usb = true`) and vfio (`gpu { mode = "passthrough" }`) | Selectable |
| 3d | Emulated aarch64 on the `virt` machine: AAVMF, virtio disks and NICs, the agent port, no display (§22.5) | Default for aarch64 VMs |
| 3b | Emulated riscv64 on the `virt` machine: OpenSBI and EDK2, virtio disks and NICs, the agent port, a 2D virtio-gpu with USB tablet and keyboard (§22.7) | Default for riscv64 VMs |
| 4 | Legacy PCs: i440fx, IDE, ISA serial, e1000, PCnet, floppy, UHCI and Cirrus | Selectable (4a to 4d); 4e in progress |
| macOS | Intel macOS on q35 and OVMF: VMware SVGA, a USB keyboard, the Apple SMC, the SMBIOS baseboard and the profile's Skylake model | Selectable |

macOS guests are a phase of their own after 2.

Phase 4 lands as 4a, the pc machine core with IDE, std VGA, COM1 agent and
COM2 log, named CPUs and local-time RTCs; 4b, e1000 and PCnet; 4c, floppy
and the PIIX3 UHCI tablet; 4d, Cirrus; and 4e, vmlab integration and the
legacy e2e lab. Each of 4a to 4d has one delivery flag in
`src/config/hypervisor.rs`, opened once its acceptance and hwref tests passed
in-tree; all four are open. A pc VM needs 4c even without a floppy, because the
QEMU hardware it mirrors always includes the UHCI tablet. The gate guests are FreeDOS 1.3, Windows 98 SE, Windows 7 7600.0.1
and TempleOS.

The pc floppy controller uses 512-byte image sectors. For DMA and programmed
I/O, the command's data length (DTL) limits the whole transfer when the size
code N is zero. Otherwise each requested unit counts as `128 << min(N, 7)`
bytes. A short write preserves the remaining bytes of the image sector.

On q35 with secure OVMF, the VMM reserves 64 MiB at the top of low RAM
for TSEG. Enabling TSEG always selects that extended size. Online restore
refuses an incompatible enabled size or SMRAM visibility flags that disagree
with the saved chipset controls.

**Refusals.** Validation (§5.1), and the lab daemon again before it builds a
machine and before each start, refuse a machine on vmlab-hv that it cannot run
yet, naming the machine, the reason and the phase that brings it. A VM runs
when it is x86_64 under KVM on the q35 machine with SeaBIOS (2a) or OVMF,
secure boot included (2c), std VGA or a virtio-vga, virtio, SATA or IDE
disks (both on AHCI), virtio-net NICs, the PS/2 keyboard with the USB tablet,
a TPM or the Hyper-V enlightenments where it asks (2c), a `gpu {}` of any mode
(2d, 2f), virtio-fs shares and a sound card (2e), `usb = true` (2f), and
a pinned `tsc` (§5.2) — the
Linux profiles and Windows 10, 11 and Server — and a macOS guest with the
`macos` profile's VMware SVGA, USB keyboard and CPU model (another `cpu_model`
for it is refused). Everything else is refused: on the pc machine, a virtio-net NIC and a pinned `tsc` (the pc machine
core with IDE, a named CPU and `agent_transport = "isa-serial"` (4a), e1000 and
PCnet (4b), the floppy and the UHCI tablet (4c) and Cirrus (4d) are delivered); a
floppy on a machine other than pc;
`accel = "tcg"` on an x86 guest (x86 guests are not emulated); another display device, NIC model or `cpu_model`, and `input =
"usb"`, outside a macOS guest; and `qemu_args`, QEMU's own argv, in every phase. QEMU runs no x86
guest (§22.4), so for an x86 machine a refusal is an error that only a change
to the machine resolves. A
container is refused on a host whose `/dev/kvm` is not usable — containers
require KVM on either hypervisor. Most of what decides a VM
comes from its template and profile, so validation reads the resolved
hardware where the template is in the store, and the daemon, which always
resolves it, finishes the check. The refusals are one list in code, which each
phase shrinks. Legacy pc reasons are collected separately, so a missing
machine core does not hide the later device requirements. A named CPU on
q35, an unknown display or NIC model, and a floppy outside pc remain
unsupported after phase 4.

**Launch.** For a container, vmlab writes a machine description beside the
machine's control socket in its runtime directory — the guest asset's kernel
and initramfs and the same kernel command line QEMU boots, the rootfs read-only
and raw, the scratch qcow2 carrying the snapshot's RAM and device state, the
`vmlab.ctl.0` and `vmlab.agent.0` ports, each NIC on its segment switch
socket, each virtiofs volume on the virtiofsd vmlab starts, and a fixed clock's
RTC base — and runs `vmlab-hv --machine <file> --control <socket> --paused`.
The hypervisor's output goes to `vmlab-hv.log` beside the console log. An
orphaned vmlab-hv is reaped by the same sweep as an orphaned QEMU, by the lab's
runtime directory in its argv. What a running machine can do beyond the
lifecycle is what vmlab-hv's handshake advertises: online snapshots from phase
1, and a VM's display and input from 2b.

**Passed network backends.** On the AF_XDP tier, the daemon creates one
multiqueue TAP interface per VM NIC, with one queue per virtio RX/TX pair
and 12-byte virtio-net headers. It sends the queue descriptors to vmlab-hv
with `SCM_RIGHTS` after the control handshake advertises `net_fds`. The
machine remains paused until every required NIC is attached. The daemon
retains its handles for interface and XDP-map cleanup. vmlab-hv never
creates a TAP or requires `CAP_NET_ADMIN`.

When available, the daemon also sends one `/dev/vhost-net` descriptor per
queue pair. All pairs use vhost-net, or all use the userspace TAP backend
when those optional files cannot be opened. Attachment errors fail launch.
The userspace TAP backend drops malformed packets and keeps receiving.
On switch connections, zero-length frames consume no guest buffers.
After reset, queue processing uses the newly negotiated header format.
Backend configuration errors are reported without silently changing the
datapath. The descriptor
order is all TAP queues followed by all vhost files, with the pair order
preserved in each group. The control queue remains in userspace. Kernel
backends quiesce before snapshots and reattach after queue state is restored.
The AF_XDP redirect and tagged host punt carry raw Ethernet without virtio
offload metadata. These NICs use the `tap_raw` attachment, which does not
advertise checksum, TCP segmentation or UDP segmentation offloads. Guests
compute checksums and segment packets in software, including when vhost-net
owns the rings. Multiqueue and vhost-net remain available. The switch
completes offloads and segments large vnet stream packets before raw TAP
egress. The hypervisor's ordinary `tap` protocol attachment retains offloads
for use with the normal kernel network stack. AF_XDP does not rely on the
kernel normalizing GSO or partial checksums during an XDP redirect.

For a VM the description is the q35 machine QEMU runs for the same
declaration, device for device at the PCI addresses QEMU's q35 gives the argv
§5.2 composes, so a template built under QEMU finds its hardware where it left
it: the agent's virtio-serial controller, the disks (`disk0` the linked clone
and the snapshot's RAM and device state carrier), the NICs with their MACs,
MTUs, stream sockets or passed TAP queues, and vmlab-hv's own iPXE build as their option ROM where
the host has one (`1af41000.rom`), the display device and its SeaVGABIOS, and
the USB tablet on an xHCI in the slot after the display, where QEMU's `-usb`
has ICH9 UHCI and EHCI controllers instead — vmlab-hv's one approved hardware
difference. CD-ROMs sit on AHCI ports after the AHCI disks, and SeaBIOS boots
in `bootindex` order: install media, then disks. SeaBIOS, SeaVGABIOS and the
iPXE ROM are found under the host config's `firmware_dir/x86_64/`, then the
distro's `/usr/share/qemu`, `/usr/share/seabios` and `/usr/share/seavgabios`. CPU policy is the host's
CPU with VMX and SVM masked unless `nested`.

**GPUs.** A `virgl` or `vulkan` GPU is the VM's one display adapter, a
virtio-vga accelerated by vmlab-hv's virtio-gpu (rutabaga and virglrenderer;
`vulkan` is its Venus mode) in the slot QEMU's `virtio-vga-gl` takes. It
renders on the host render node §5.2's host GPU pick resolves, which the
description names; vmlab-hv never chooses one, so a paravirtual GPU no declared
host GPU resolves for renders on the host's first render node and the start
says so. The Vulkan environment, the PCI filter layer and keep-awake are the
ones vmlab computes for QEMU, in vmlab-hv's own environment. A host GPU's
`qemu_binary` and `qemu_env` are QEMU's: on vmlab-hv each is ignored with a
warning that `validate`, `up` and the start give, so an entry written for QEMU
(`RENDER_SERVER_EXEC_PATH` above all) cannot replace the Venus render server of
vmlab-hv's bundle. A `vulkan` VM whose vmlab-hv would start another render
server (one inherited from the environment, or the build-time one of a
vmlab-hv that is not a bundle launcher) warns at the same three places.
Scanouts reach the native frame protocol as dma-bufs, so
screenshots, vision and the recorder see the GL desktop. If the console
viewer cannot import a dma-buf, it requests shared memory and keeps using
it across reconnects for the rest of that viewer session. `passthrough` hands
the declared host GPU to the guest as a vfio device ahead of the VM's own
display, at the address QEMU's `vfio-pci` takes, and the card's other functions
bound to `vfio-pci` with it at the same guest slot (§5.2, `passthrough_functions`).
vmlab-hv takes only a function
already bound to `vfio-pci` and refuses the machine otherwise; neither it nor
vmlab ever binds, unbinds or resets a host device, so binding is the host
owner's, as under QEMU.

**Shares.** A VM's virtio-fs shares are served by vmlab-hv's own in-process
virtio-fs device straight from the host directory, read-only where the share
is, after the tablet as QEMU's `vhost-user-fs-pci` devices come last — no
virtiofsd runs for them, and their state rides vmlab-hv's online snapshots.
The device strips guest `O_NOATIME` and `O_DIRECT` from host opens. Directory
listings use guest inode numbers. Plain `READDIR` reserves numbers for recent
names until lookup, without opening the files. These bounded reservations
can expire before lookup and do not survive a snapshot restore.
What serves virtio-fs is asked per machine: a share whose guest cannot mount
virtio-fs falls back to SMB by §7.5's rules, a Windows guest is warned about
as there, and a QEMU VM in the same lab still uses the host's virtiofsd or SMB.
Container volumes stay on the host's virtiofsd over vhost-user.

**USB.** Under `usb = true` the tablet's xHCI is also the passthrough
controller, `usbx`, which QEMU adds in the same slot and hangs the tablet on
too. `vmlab usb attach` and `detach` (§5.2.1) are vmlab-hv's `device_add` and
`device_del` with QEMU's `usb-host` arguments, and a detach completes when
vmlab-hv reports `device_deleted` for the device, as QEMU's `DEVICE_DELETED`.
The two-second unplug watch also removes devices vmlab-hv reports deleted
on its own and emits `usb.detached` with `reason = "unplugged"` even when
sysfs still lists the same device. Host USB commands use a separate control
connection so lifecycle commands can proceed during host claims and releases.
Queued transfers cannot reach a disabled root port or a replacement device
on a reused port. An xHCI controller reset clears the USB input devices'
configuration and queued reports. Host USB completions distinguish endpoint
stalls, babble and transaction errors (including timeouts). The xHCI reports
short OUT transfers using the byte count returned by the host.

**Media.** `eject_cdrom()` is vmlab-hv's `eject_media` on the install CD-ROM,
`cd0`, offered where vmlab-hv advertises `media`: it takes the medium out
even while the guest holds the drive locked and leaves the tray closed and
empty, as QEMU's forced `eject` and `blockdev-close-tray` do.

**Audio.** `audio = true` (§11) is an HDA function at 00:1b.0 whose node
vmlab names `vmlab.<lab>.<machine>`, with the microphone as its capture
stream where `microphone = true`.

On OVMF the firmware is QEMU's two pflash drives: the CODE image vmlab's
firmware lookup chose for the VM's secure-boot setting and the VM's own VARS
copy, never the template's, with secure boot armed where the VM asks. There
is no `bootorder` under OVMF, which keeps its own in the VARS, as QEMU sets
`bootindex` under SeaBIOS only. A TPM is the swtpm vmlab starts for QEMU's VMs,
on the same socket. The Hyper-V enlightenments are QEMU's list, name for name,
with `avic` where the host's KVM virtualises the APIC. A NIC's option ROM is
vmlab-hv's combined legacy and EFI iPXE image (`virtio-net.rom`) where the host
has it.

**Guest reset.** vmlab-hv resets a VM in place when its guest reboots, as
QEMU does: the process runs on, its control, display, agent and NIC sockets
stay open, and it reports a `reset` event (its description's `exit_on_reset`
would end the process instead; vmlab never sets it). To the lab it is one run:
no `vm.stopped`, no second `vm.ready`, and a script waiting with
`wait_rebooted` sees the new boot. On the event vmlab drops its connection to
the old agent and clears the VM's readiness, which returns once the rebooted
guest's agent answers the handshake; a recording carries on across it. A Windows clone
reboots through sysprep's specialize pass and its first-boot provision on
every first start. On x86, an in-place reset keeps the configured CPU model
and restores the power-on control registers, including CR4.

**Display.** A VM on vmlab-hv has no QMP: its framebuffer and input are
vmlab-hv's native frame protocol on `display.sock` in the machine's runtime
directory — shared-memory frames with damage rectangles, the cursor as its own
shape and position, resizes, keys by QEMU qcode and an absolute pointer. Screenshots,
OCR, image matching, `send_keys`, `type_text` and the mouse use it, and so
does the console recorder (§11.1), which reconnects across a restart or a
restore like it does to RFB and draws the guest's own pointer where the guest
puts it. Scripted input uses the native socket even for a VNC input profile.
The daemon drains keyboard LED reports even when input is idle. It retries
an input batch once on a fresh connection if the first message fails to
write. If a later write fails, it reports the error without replaying the batch.
Once a chord, click or drag starts, the daemon finishes the release even if
the caller cancels. A disconnect releases that connection's held input.
RFB pointer motion reports button changes only, with wheel steps handled
separately. vmlab-hv serves RFB on `vnc.sock` beside it for human viewers, so
`vmlab console` and `gui = true` work unchanged. An RFB connection requests
CPU copies of frames only after the viewer sends ClientInit. The RFB server
ignores keysyms outside its US keyboard map and logs a warning on the first
such event per connection without recording the key. The lab daemon treats the
display peer as untrusted: it takes a frame buffer only when it is shared
memory (a memfd) at least as large as the surface it holds, and it gives up
on a handshake on `display.sock` or `vnc.sock` that has not finished within
10 s, and on a recording stream with no surface by then.

**Virtio PCI interrupts.** When a guest disables MSI-X, pending vectors
and unread interrupt status cause INTx to assert unless the guest has
disabled INTx in the PCI command register. The guest can still poll and
clear interrupt status while INTx is disabled. A virtio reset clears
pending interrupts, including masked MSI-X vectors.

**Disk durability.** If a host sync fails on a writable qcow2 image,
vmlab-hv rejects further writes and flushes on that open image. Reopening
the image cannot guarantee recovery of writes lost during the failed sync.

Writable opens rebuild refcounts for qcow2 version 2 and dirty version 3
images. Recovery reuses a free contiguous range when one fits the replacement
table and blocks. It keeps the current metadata intact until the replacement
is synced and the header points to it. Growth and recovery refuse a qcow2
refcount table larger than the 8 MiB limit enforced at open.

**Snapshots.** Every snapshot records the hypervisor that took it. An online
snapshot holds RAM and device state in that hypervisor's own format, so
restoring it on a machine selected for the other one is refused, naming the
hypervisor that took it. See §22.3 for QEMU online snapshots after migration.
An offline snapshot is a plain qcow2 internal snapshot and
restores under either. Creating or deleting an internal snapshot preserves
the other qcow2 records, including fields written by other tools. If a disk
has multiple snapshots with the requested name, listing shows them all
and restore, deletion and conversion by that name refuse the ambiguity.
A snapshot recorded before vmlab kept the field was
QEMU's. A VM on vmlab-hv with a `gpu {}` of any mode takes no online snapshot
and loads none, because neither an accelerated renderer's state nor a
passed-through device's is vmlab-hv's to save; offline snapshots are
unaffected. Host USB devices refuse an online snapshot while attached, on
either hypervisor (§5.2.1).

### 22.1 Amendment: automatic selection for modern VMs and containers

This amendment replaces the original QEMU defaults above. Supported new
containers and modern VMs default to vmlab-hv. Selection follows this order:

1. The machine's explicit `hypervisor`.
2. An explicit host `hypervisor { vm = ... container = ... }` setting for its kind.
3. The machine's persisted hypervisor identity, subject to the x86 migration in §22.3.
4. For a new machine, vmlab-hv when `vmlab_refusals` returns no reasons, otherwise QEMU.
   Since §22.4, a new x86 machine always selects vmlab-hv, and its refusals are errors.

Container fallback uses `container_refusals`. Containers require KVM, including
when QEMU is selected: without it start fails with `KVM is required`, never TCG.
Existing container scratch disks without an identity are treated as QEMU disks
for selection and follow the migration rule in §22.3.

Automatic fallback does not raise a vmlab-hv validation error. `status` shows
the selected hypervisor and fallback reason. JSON includes `hypervisor` and
`hypervisor_fallback`; `up` prints an info line naming the VM and reason.
Explicit vmlab selections, including a host override, still refuse unsupported
hardware. Missing binaries and runtime failures do not trigger fallback.

### 22.2 Amendment: the warning release before QEMU's x86 removal

This section records the warning release before x86 and x86_64 QEMU removal.
See §22.3 for how migration changes selection and warnings. In the warning release,
`up`, `vm start`, `validate` and `status` printed one warning for each x86
machine that ran on QEMU. The warning named the machine, the reason and the
fix. The reasons were an
explicit `hypervisor = "qemu"`, the host default, the persisted identity,
`qemu_args`, and a `vmlab_refusals` reason. Where vmlab-hv would still refuse
the machine after the fix, the warning listed the refusals. The warning
replaced the `up` info line for x86 machines.

A host without usable KVM for x86 got one warning per lab that had such a
machine: x86 guests will need KVM.

`status --json` provided the listing. Each x86 machine on QEMU carried
`qemu_removal { reason, warning, online_snapshots }`, where `reason` is
`explicit`, `host_default`, `existing`, `qemu_args` or `refused`, and the lab
carried `host_warnings`. A lab with no daemon answered from the lab file and
its persisted state, with a top-level `qemu_removal` list that adds `machine`.
`online_snapshots` names the machine's online snapshots taken under QEMU. They
stay on disk. After the removal, restore of one by name is refused with a
message to convert to offline first, and no converter exists: the user
restores it, stops the machine and takes an offline snapshot before upgrading.

Before the first boot can create disks, vmlab persists the selected hypervisor
in `.vmlab/state.json`. The choice survives stops, reloads and daemon restarts
until `destroy`, an explicit machine or host setting, or the migration in
§22.3. For existing disks without an identity, the most recent snapshot
supplies the identity when it records a hypervisor. Otherwise vmlab infers
QEMU. A recorded identity takes precedence over
snapshot history. Worktree clones inherit the source identity. Deferred template
pulls resolve selection against the downloaded hardware before boot.

Online snapshots remain bound to their recorded hypervisor. Explicitly moving
a machine does not convert its snapshots. Offline snapshots remain portable.
The e2e runner defaults to `--hypervisor vmlab` and leaves containers unpinned
to exercise automatic selection, retaining explicit QEMU-only runs.

Pinned TSC and N6-N8 networking are supported on vmlab-hv. A supported new VM
with `tsc = "host"` still selects vmlab-hv; its first KVM start probes and
persists the frequency as described in §5.2. The e2e `fastpath` scenario follows
the selected hypervisor. Kernel fast-path tiers require the host capabilities
described in §9.1. `qemu_args`, legacy PC/i440fx, macOS and non-KVM policies
continue to select QEMU automatically.

### 22.3 Amendment: migrate existing x86 QEMU machines

An x86 or x86_64 VM or container whose selected identity would be QEMU
because of its existing disks moves to vmlab-hv at the next start. An
explicit machine setting or applicable host default takes precedence. The
identity inferred from an older disk or snapshot follows the same rule.
Worktree clones use the identity inherited from their frozen generation,
and the new identity is saved in the starting lab's `.vmlab/state.json`.

Machine `status` reports the hypervisor selected for the next start, so it
can show vmlab-hv while the saved identity is still QEMU. At start,
vmlab-hv checks the resolved hardware. A refusal fails the start with its
reason and leaves the saved identity intact. After the checks pass, vmlab
saves the switch before boot and `up` prints one migration notice. Later
starts with that identity are silent about the switch.

Offline snapshots, including available freeze points, remain restorable.
Online QEMU snapshots stay on disk. `vmlab snapshot list` marks them
unrestorable by name when vmlab-hv is selected. Restoring one by name
returns a refusal with instructions to use a release that can restore it
under QEMU, stop the guest, and capture an offline snapshot before upgrading.

The removal warnings in §22.2 applied to x86 machines selected for QEMU
through an explicit setting or automatic fallback until §22.4 made each of
those an error. The `existing` warning reason belongs to the warning release
because these identities now select vmlab-hv.

### 22.4 Amendment: QEMU runs no x86 guest

This amendment removes QEMU as a hypervisor for x86 and x86_64 guests (HV-D29,
MEM-40). It replaces the warnings of §22.2. QEMU stays for aarch64 and riscv64
guests, under KVM where the host is that architecture and TCG elsewhere, and
`qemu-img` stays the image tool for every machine.

- **Firmware shadowing.** On pc and q35, a write-only PAM bank serves ROM
  to CPUs and emulated devices. Their writes update shadow RAM, visible
  once the guest enables reads. VFIO maps such banks as read-only ROM.
  External virtiofsd has a static, writable mapping of shadow RAM at
  0xc0000–0xfffff independent of PAM settings. Guests must enable shadow
  reads and writes before using that range for shared buffers. The backend
  receives neither ROM nor SMRAM.
- **Selection.** Automatic selection puts every x86 VM and every container on
  an x86_64 host on vmlab-hv. It does not fall back to QEMU: a
  `vmlab_refusals` reason is an error from validation (§5.1) and from the lab
  daemon before it builds the machine and before each start. A machine of
  another architecture still falls back to QEMU with a reason in `status`.
- **Settings that name QEMU.** `hypervisor = "qemu"` on an x86 machine, and a
  host default `hypervisor { vm = "qemu" }` or `{ container = "qemu" }` that
  reaches one, are validation errors that name the replacement: set
  `hypervisor = "vmlab"` or remove the setting. `qemu_args` on an x86 VM is a
  validation error that names the vm block's own hardware keys and profiles as
  the replacement. On another architecture each stays valid.
- **KVM.** vmlab-hv runs under KVM only. An x86 machine on a host without
  usable `/dev/kvm`, or on a host that is not x86_64, fails validation and
  start with an error that says KVM is required and how to enable it. There
  is no TCG fallback for x86 guests.
- **The argv builder.** QEMU's argv is composed for the `virt` machine only.
  The q35 and pc composition, the Hyper-V CPU flags, the pinned TSC and its
  QEMU probe, the Apple SMC device, ISA serial, the floppy, the SeaBIOS splash
  and the x86 boot-order hints are gone from the QEMU path; vmlab-hv's
  machine description carries them. A launch of an x86 guest on QEMU is
  refused before an argv exists.
- **Surfaces.** The `qemu_removal` field on a machine, the lab's
  `host_warnings` and the warning lines of §22.2 in `up`, `vm start`,
  `validate` and `status` are removed: no x86 machine reaches QEMU to earn
  one.
- **Existing machines.** §22.3 is unchanged: an existing x86 QEMU identity
  moves to vmlab-hv at the next start, or that start fails with the refusal.
  Online QEMU snapshots stay on disk and are refused by name with the
  instructions of §22.3.
- **Host config.** A host config written for the QEMU path still loads. A
  host `gpu` block's `qemu_binary` and `qemu_env` are ignored on vmlab-hv
  with a warning that names the field, and still apply to a VM of another
  architecture on QEMU.
- **What vmlab-hv cannot run yet.** A guest that vmlab-hv refuses, macOS and
  `accel = "tcg"` among them, does not run on this release. QEMU itself
  runs no machine since §22.8.
- **e2e.** A vmlab run leaves both kinds to automatic selection, so the x86
  scenarios run on vmlab-hv and `arch.emulated`'s aarch64 guest runs on QEMU
  (on vmlab-hv since §22.5).
  `--hypervisor qemu` runs `arch.emulated` alone. The x86 features that only
  QEMU ran, `vm.hw.qemu_args` and the external-virtiofsd checks, are removed.

### 22.5 Amendment: vmlab-hv runs aarch64 guests (phase 3d)

This amendment moves aarch64 VMs to vmlab-hv at the end of its phase 3d
(the operator's decision Q4 of `hv/docs/plans/phase-3d-aarch64/DESIGN.md`).
QEMU stays available for aarch64 as a troubleshooting tool, selected by a
setting, and not as a product path. riscv64 stayed on QEMU until phase 3b
(§22.7).

- **The machine.** vmlab-hv runs an aarch64 VM on its emulator, on an x86_64
  host, with or without `/dev/kvm`: the `virt` machine of one to 32 vCPUs,
  with a GICv2 up to eight and a GICv3 with its ITS above (the vCPU count
  alone chooses it, and no lab-file key does; a machine of eight or fewer
  keeps the GICv2 its guest and its snapshots know), a CPU with no PMU of the model
  `cpu_model` names (phase-aarch64-v8x Q1 O1): `vmlab-v8.0`, the default and
  the CPU of every machine without the key, an Armv8.0-A CPU with CRC32, AES,
  SHA1 and SHA2; or `vmlab-v8.5`, which adds the instruction sets of Armv8.1
  to v8.5 (LSE, RDM, FP16, FHM, DotProd, SHA3, SHA512, JSCVT, FCMA, LRCPC,
  LRCPC2, FlagM, FlagM2, FRINTTS, SB), PAN, UAO, HPDS, DIT, SSBS, E0PD, the
  LORegions registers, the TLBI range forms and the 16K granule, with no
  pointer authentication, BTI or EL2. The default model goes into vmlab-hv's
  machine description as no `cpu_model` at all, so no existing machine
  changes; an online snapshot records the model, and its restore under
  another is refused,
  AAVMF on two flash banks, a PL011 serial console, PSCI, and the agent's
  virtio-serial port, virtio-blk disks and virtio-net NICs as PCI functions
  in the slots QEMU's `virt` argv gives them, so a template built under QEMU
  finds them where it expects. CD-ROMs are read-only virtio-blk, as under
  QEMU. Online and offline snapshots work.
- **Firmware.** The AAVMF pair is looked up as for QEMU (§5.2): the host
  config's `firmware_dir`, vmlab's bundle, then the distro's. Each VM has its
  own VARS copy. The x86 OVMF size check does not apply.
- **Display and input.** The display is a 2D virtio-gpu without VGA, QEMU's
  `virtio-gpu-pci` (a profile's `virtio-vga` or `virtio-gpu` resolves to it
  on `virt`), in the slot after the NICs, served on `display.sock` and
  `vnc.sock` as every vmlab-hv display is. The xHCI in the slot after it
  carries the USB tablet and a USB keyboard: `virt` has no PS/2 controller,
  so the keyboard is always there, also where QEMU adds `usb-kbd` only under
  `input = "usb"`. AAVMF draws its console on the GPU and reads the
  keyboard. `vm screenshot`, `vm type` and the other screen and input verbs,
  `vmlab record`, `--record` and `gui = true` work. Any other display device
  is refused like any other device the machine lacks (#1225). A VM with no
  display device runs headless on its serial console (`vmlab logs`), is
  reached with `vmlab exec` and `vmlab shell`, and its screen and input
  verbs say the machine has no display.
- **CD-ROMs, USB and sound** (#1226). The CD-ROMs are ATAPI drives on the
  ports of one AHCI function, in the slot QEMU gives the first one's
  read-only virtio-blk disk; each further CD-ROM keeps its own slot empty, so
  every later function sits where QEMU puts it. `eject_cdrom()` empties the
  install CD-ROM, and vmlab-hv's `change_media` puts another medium in a
  drive; the guest sees each media change. Under QEMU the CD-ROMs stay
  read-only virtio disks, and an eject there is refused by name. `usb = true`
  makes the xHCI of the tablet the passthrough controller `usbx`, as on q35.
  `audio` is a virtio-snd in the slot after the shares, which plays into the
  host node `vmlab.<lab>.<machine>`; `microphone` adds its capture stream.
- **Refusals.** vmlab-hv refuses, for an aarch64 VM: a host that is not
  x86_64; `accel = "kvm"`; `qemu_args`; a machine other than `virt`; firmware
  other than UEFI; more than 32 vCPUs or less than 64 MiB; a display
  device other than the virtio-gpu; a `gpu {}` block; a TPM; a `cpu_model` other than
  `vmlab-v8.0` or `vmlab-v8.5`; a NIC model other than
  virtio-net; `agent_transport = "isa-serial"`; an Apple SMC; and a floppy.
  `accel = "tcg"` is accepted and changes nothing.
- **Shares and NICs.** A share is virtio-fs served in process, as on an x86
  VM, in the slot after the xHCI; `transport = "auto"` places it there. A
  NIC takes the stream socket or the kernel fast path's TAP queues, which
  vmlab-hv serves in userspace: the machine is handed no vhost-net file, and
  vmlab-hv refuses one, because the kernel writes guest RAM past the
  emulator's tracking of translated code (#1227). An external virtiofsd is
  refused for the same reason.
- **Selection.** Automatic selection puts every new aarch64 VM on vmlab-hv.
  There is no QEMU fallback: when `vmlab_refusals` names a reason,
  `vmlab validate`, `up` and `vm start` fail with the refusal, which names
  the VM and each device the `virt` machine lacks, as §22.4 says for an x86
  machine. An explicit
  `hypervisor = "qemu"` or a host default `hypervisor { vm = "qemu" }` puts it
  on QEMU, which is how a lab uses QEMU to troubleshoot.
- **Existing machines.** An aarch64 VM whose identity is QEMU, saved or
  inferred from its disks, moves to vmlab-hv at its next start under the
  rules of §22.3: `status` shows vmlab-hv before the switch is saved, the
  start checks the hardware, saves the switch before boot, and `up` announces
  it once. When vmlab-hv refuses it, the start fails with the refusal and
  keeps the old identity. It does not stay on QEMU; an explicit
  `hypervisor = "qemu"` puts it there to troubleshoot. Offline snapshots carry
  over. Online QEMU snapshots are refused by name, with §22.3's instructions.
- **Known limit.** Emulated aarch64 is slow next to KVM, and a heavily
  loaded host can push a guest's boot past its own timeouts: Fedora 44 at one
  vCPU fell into emergency mode on systemd's 90 s device timeout at a host
  load of about 14. Run an aarch64 guest on a host that is not heavily
  loaded, and give it two vCPUs.
- **e2e.** A vmlab run puts `arch.emulated`'s aarch64 guest on vmlab-hv. A QEMU
  run pins it to QEMU.

### 22.6 Amendment: Raspberry Pi machines (phase raspi)

This amendment adds the vmlab side of vmlab-hv's phase raspi (rows RV1 to
RV5 of `hv/docs/plans/phase-raspi/DESIGN.md`, card RC8). A VM may be a
Raspberry Pi board rather than a generic machine.

- **The declaration.** `board = "<name>"` on a `vm` or a `template` names
  the board: the boards of group B2 (`pi4b`, `pi400`, `cm4`), of group B1
  (`pi3b`, `pi3bplus`, `pi3aplus`, `cm3`, `cm3plus`, `zero2w`) and of group
  B3 (`pi5`, `pi500`, `cm5`, card RC17). A template
  records its board and its clones inherit it. The board decides the
  machine (`machine` resolves to `raspi`), the devices, the CPU and the RAM
  sizes; there is no firmware to choose. The VM is `aarch64` and runs on
  vmlab-hv's emulator only, with no QEMU fallback: `hypervisor = "qemu"` is
  a validation error.
- **Validation.** A board VM is refused, one line per reason naming the
  board: a RAM size the board is not made with (the revision code holds no
  other), more than four vCPUs (fewer are allowed), a second disk, a CD-ROM,
  a floppy or `media`, more than one NIC, a `gpu {}`, audio (macOS on the M1
  has it, §22.9), `usb`, a TPM, a
  `cpu_model`, any firmware setting, a fixed `clock`, and an agent channel
  other than the board's UART. Unset `cpus` and `memory` take the profile's where the board
  has that size, else four and the board's largest size up to 2 GiB. A board
  template is refused an `iso` or `scratch` source and `media` or `disk`
  blocks.
- **The description.** vmlab-hv's `raspi` machine of the board, booted by
  its firmware stage (`board_firmware`) from the VM's one disk as the SD
  card, at power-on and at each reset; the board's own NIC (GENET on group
  B2, the LAN7800 of the 3B+, the LAN9514's network function on the other
  boards of B1: the Pi 3B's own, and a USB adapter on the 3A+, the CM3, the
  CM3+ and the Zero 2 W, which have no wired network; RP1's Cadence GEM on
  group B3) on the plain stream socket, never a TAP; the
  firmware's framebuffer on `display.sock` and `vnc.sock`, so the screen
  verbs work; the PL011 console as the serial log; and the agent on the
  board's second UART. The SD card carries an online snapshot's machine
  state on every board. Shares ride SMB: a board has
  no virtio-fs device.
- **The agent.** `agent_transport = "board-uart"` is the channel of a board.
  vmlab-hv's firmware stage enables the second UART (the mini UART on group
  B1 and B2, RP1's PL011 `uart0` on group B3) and names its node in `/chosen/vmlab,agent-uart` of the tree the
  kernel gets. The Rust agent reads that property, finds the tty whose
  `device/of_node` is that node, and serves the full protocol on it with the
  framing of its serial fallback, speaking first as on COM1. The host side
  connects to the socket of that UART.
- **Profiles.** `raspios` and `ubuntu-raspi` set `agent_transport =
  "board-uart"`, four vCPUs, 2 GiB and `acpi_shutdown = false` (a board has
  no ACPI power button; the agent's `poweroff` ends the machine), and nothing
  the board decides.
- **Templates from an image.** A `source "image"` is a published raw image,
  `.img` or `.img.xz`, unpacked into the build's work directory and imported
  as the base; it becomes the SD card of a board template. A board has no CD
  drive, so the agent comes in the way Raspberry Pi Imager and Ubuntu use:
  before the first boot the build copies the `aarch64` agent and the
  bootstrap's `install.sh` to `vmlab/` on the image's FAT boot partition and
  appends to its cloud-init `user-data` one `runcmd` entry and, where the
  image names no users, `users: [default]`: Raspberry Pi OS ships no user,
  and its first-user dialog holds `multi-user.target`, after which
  cloud-init's final stage runs; cloud-init masks that dialog when it adds
  the default user (`pi`, password locked). The current
  Raspberry Pi OS image carries a cloud-init NoCloud seed on its boot
  partition (`user-data`, `meta-data`, `network-config`), as Ubuntu for Pi
  does (RU2). The image's own files stay as published; a `user-data` that
  is not `#cloud-config`, or that has its own `runcmd`, is refused. The
  build needs `xz` and mtools.
- **The clock.** Group B1 and B2 have no clock chip. `clock = "host"` sets
  the guest's time through the agent at the handshake (§7.3), and no RTC
  start is described. A fixed clock is refused on these boards.
- **e2e.** The `raspi` scenario builds a template from Raspberry Pi OS Lite
  on a Pi 4B, brings up a lab VM on it, waits for agent readiness and runs
  `vmlab exec` (`vm.raspi`).

### 22.7 Amendment: vmlab-hv runs riscv64 guests (phase 3b)

This amendment moves riscv64 VMs to vmlab-hv at the end of its phase 3b
(rows H1 to H6 and F1 to F3 of `hv/docs/plans/phase-3b-riscv64/DESIGN.md`,
card C11). QEMU stays available for riscv64 as a troubleshooting tool,
selected by a setting, until its code is removed, as for aarch64 (§22.5).

- **The machine.** vmlab-hv runs a riscv64 VM on its emulator, on an x86_64
  host, with or without `/dev/kvm`: QEMU's `virt,acpi=off` map of one to
  eight harts (the limit of the aarch64 machine's GICv2, so that the two
  lists are one) and 64 MiB to 14 GiB, an RV64GC CPU with Zba, Zbb and Zbs
  and Sv39 and Sv48, the PLIC, the CLINT, the goldfish RTC, a 16550 serial
  console, and the agent's virtio-serial port, virtio-blk disks, the CD-ROMs
  as read-only virtio-blk and virtio-net NICs as PCI functions on INTx, in
  the slots QEMU's `virt` argv gives them, so a template built under QEMU
  finds them where it expects. Online and offline snapshots work.
- **Firmware** (§5.2). OpenSBI runs first, in M-mode from the base of RAM,
  and then EDK2 `RISCV_VIRT` from the first flash bank with the VM's own
  variables in the second. vmlab bundles both under `firmware/riscv64/`:
  OpenSBI 1.8.1's `fw_dynamic.bin` from Debian's `opensbi` package, pinned
  by version and sha256 (the version QEMU 11.1.3 loads), and its own EDK2
  build from the edk2 source the x86_64 OVMF build pins, with the vmlab boot
  logo and the UEFI shell, both images 32 MiB; `COPYRIGHT` holds both
  packages' Debian notices. Each is looked up as AAVMF is: the host config's
  `firmware_dir` (`<dir>/riscv64/`, authoritative for the arch), the bundle,
  then the distro's (`qemu-efi-riscv64` or `edk2`, and QEMU's
  `opensbi-riscv64-generic-fw_dynamic.bin`).
- **Display** (#1442). The display device the profile names is a 2D
  virtio-gpu (QEMU's `virtio-gpu-pci`), with the xHCI of the USB tablet and
  keyboard after it, both PCI functions on INTx, as on the aarch64 machine
  (§22.5): EDK2 draws its logo and shell on it and Linux its console, and
  the screen, input and recording verbs reach it. Another display device is
  refused by name. A VM with no display device runs headless on its serial
  console (`vmlab logs`), and its screen verbs say it has no display.
- **Refusals.** vmlab-hv refuses, for a riscv64 VM, each by name with a text
  that names riscv64: a host that is not x86_64; `accel = "kvm"`;
  `qemu_args`; a machine other than `virt`; firmware other than UEFI; secure
  boot; more than eight vCPUs, less than 64 MiB or more than 14 GiB; a
  `gpu {}` block; `usb = true`; a TPM; `audio` or `microphone`; a
  `cpu_model`; a NIC model other than virtio-net; a UART agent transport; an
  Apple SMC; the window device; and a floppy. `accel = "tcg"` is accepted
  and changes nothing.
- **Shares and NICs.** The machine has no virtio-fs: `transport = "auto"`
  places a share on SMB, and `transport = "virtiofs"` fails the start. A
  NIC takes the stream socket or the kernel fast path's TAP queues, served
  in userspace with no vhost-net file, as on aarch64.
- **Selection.** Automatic selection puts every new riscv64 VM on vmlab-hv,
  with no QEMU fallback: when `vmlab_refusals` names a reason, `vmlab
  validate`, `up` and `vm start` fail with the refusal. An explicit
  `hypervisor = "qemu"` or a host default `hypervisor { vm = "qemu" }` puts
  it on QEMU to troubleshoot.
- **Existing machines.** A riscv64 VM whose identity is QEMU moves to
  vmlab-hv at its next start under the rules of §22.3 and §22.5, and keeps
  the old identity when vmlab-hv refuses it. Offline snapshots carry over;
  online QEMU snapshots are refused by name, with §22.3's instructions.
- **Known limit.** A riscv64 boot on the emulator takes about twice QEMU's
  time on the same host (phase 3b C10: 40 to 140 s to agent ready on helios
  under load). Phase 3c is about speed.

### 22.8 Amendment: QEMU runs no machine (phase 3d C16)

This amendment removes QEMU as a hypervisor (card C16 of
`hv/docs/plans/phase-3d-aarch64/DESIGN.md`, held by the operator's decision
Q3 until riscv64 ran on vmlab-hv, §22.7). vmlab-hv runs every machine.
`qemu-img` stays an image tool (`VMLAB_IMAGE_TOOL=qemu-img`).

- **SMBIOS identity.** On q35, pc and both `virt` architectures, the
  SMBIOS Type 1 system UUID and the fw_cfg UUID identify the effective lab
  and machine name. Restarts and hardware changes preserve the UUID.
  A clone in a different lab instance or under a different machine name
  gets a different UUID. Reusing both names reuses the UUID.
- **Selection.** Every machine that no setting names a hypervisor for runs on
  vmlab-hv, on any host. There is no fallback: a `vmlab_refusals` reason is
  an error from validation and from the lab daemon, and a machine whose
  architecture or host vmlab-hv does not run (a host that is not x86_64
  among them) does not run.
- **Settings that name QEMU.** `hypervisor = "qemu"` on any machine, and a
  host default `hypervisor { vm = "qemu" }` or `{ container = "qemu" }` that
  reaches one, are errors from validation and from `up` and `vm start` that
  name the replacement: set `hypervisor = "vmlab"` or remove the setting. The
  value stays in the schema so that the error can name it. `qemu_args` is
  refused on every VM, as vmlab-hv's refusals already said (HV-D16).
- **Existing machines.** An existing QEMU identity of any architecture moves
  to vmlab-hv at its next start under §22.3, and keeps the old identity when
  vmlab-hv refuses it. Online QEMU snapshots stay on disk and are refused by
  name with §22.3's instructions. The orphan reaping of the supervisor still
  recognises a QEMU an earlier release left running, so an upgrade does not
  leave one holding a lab's disks.
- **Code.** The QEMU adapter of the Hypervisor seam, the QMP client, QEMU's
  argv builders for VMs and containers and the accelerator plan with its TCG
  fallback are gone. A guest's accelerator follows its architecture: KVM for
  an x86 guest, vmlab-hv's emulator for an aarch64 or riscv64 one.
- **Host config.** A host `gpu` block's `qemu_binary` and `qemu_env` still
  load, and are ignored with a warning that names the field.
- **e2e.** `--hypervisor qemu` has no machine left to run; the suite runs on
  vmlab-hv.

### 22.9 Amendment: the Apple M1 machine (phase asahi)

This amendment adds the vmlab side of vmlab-hv's phase asahi (row N27 of
`hv/docs/plans/phase-asahi/DESIGN.md`, card Z15). A VM may be the Mac mini
of 2020 with the M1 (board J274, the T8103), vmlab-hv's `apple` machine. No
Apple file takes part in its boot (D1 of the design): its guest software is
m1n1, U-Boot and Linux.

- **The declaration.** `board = "j274"` on a `vm`, with `m1n1 = "<path>"`,
  relative to the lab root: the m1n1 Mach-O with its payloads appended, as
  Asahi installs it (the kernel, the device trees, an initramfs or U-Boot,
  and m1n1's variables). vmlab-hv's boot stage loads it in place of iBoot at
  power-on and at each reset. `m1n1` is required on a `j274` VM, must name a
  file, and is refused on every other VM. The machine resolves to `apple`.
  The VM is `aarch64` and runs on vmlab-hv's emulator only, with no QEMU
  fallback. A VM that clones a `j274` template needs no `m1n1` of its
  own: it boots the one the template sealed, unless it names one.
- **Templates (card #1676).** A template may set `board = "j274"` with
  `m1n1 = "<path>"`, relative to the template root. It is `aarch64`, starts
  from an `image` (a raw GPT disk in blocks of 4096 bytes), `qcow2` or
  `template` source, and attaches no media or second disk. Before the first
  boot of an `image` source the build writes the agent into the image's
  btrfs root with guestfish, as the bootstrap's `install.sh --root` installs
  it, with the device timeout drop-in, a drop-in that keeps `initial-setup`
  off the agent's port, and the image's SELinux labels. The seal stores the
  Mach-O beside the disk as `m1n1.macho`; a layered template boots its
  source's unless it names one. Export and import carry the Mach-O; a
  registry push refuses the template.
- **Validation.** The board refusals of §22.6, with the machine's own
  limits: eight cores (unset `cpus` is four), 8 or 16 GiB (unset `memory` is
  the profile's where it is one of them, else 8 GiB), and the agent on the
  `asahi` profile's channel. Each refusal names `phase asahi N27`.
- **The description.** vmlab-hv's `apple` machine of the J274 with the CPU
  `apple-m1`, which starts at EL2 as the chip does; the boot `kernel` is the
  VM's m1n1 Mach-O; the VM's one disk is the namespace of the ANS2, the
  machine's internal storage, carrying an online snapshot's machine state;
  its NIC is the LAN7800's network function as a USB adapter in type C
  port 0 on the plain stream socket (a macOS machine has the Mac mini's own
  wired port, see "The network of a macOS machine"); the boot framebuffer on
  `display.sock` and `vnc.sock`, with a USB keyboard and tablet in type C
  port 0; the first serial port as the serial log; and the agent on the
  second serial port (`com2`, `serial@235208000`, AIC IRQ 607), which the
  trees of the T8103 boards enable. The machine's clock is the host's,
  through its SMC; a fixed `clock` is refused. Shares ride SMB.
- **The agent.** As on a Raspberry Pi (§22.6): `agent_transport =
  "board-uart"`, and the agent finds its port by `/chosen/vmlab,agent-uart`.
  On this machine the guest image sets that property, through m1n1's
  variable `chosen.vmlab,agent-uart=/soc/serial@235208000` appended to the
  Mach-O, which m1n1 writes into the Linux tree's `/chosen`.
- **The GPU (card GZ12, `hv/docs/plans/phase-asahi/GS1-GPU.md`).** `gpu {
  mode = "agx" }` on a `j274` VM, its own or its template's, gives the guest
  the M1's GPU: vmlab-hv's model of the AGX beside the boot framebuffer,
  which runs the jobs of Asahi's GPU driver and Mesa's `asahi` through the
  host GPU's Vulkan and shows the guest no host device. `agx` is the only
  mode of a `j274` (each other mode is refused, naming `agx`) and is refused
  on every other VM; `vram` and `virtual_display` are refused with it. The
  host GPU is picked as for `vulkan` (§5.2: `host_gpu`, else the default,
  else the first render node with a warning), and validation runs the same
  pick. The description's display is `apple-boot-fb` with `gpu = "agx"` and
  the picked GPU's `render_node`; the emulator's environment gets the
  loader filter of `vulkan` (`VK_LOADER_DRIVERS_SELECT` from the driver, or
  the host GPU's `vulkan_icd`) and not the PCI-filter layer. The host's
  driver keeps the shaders that it compiled in vmlab's own `shaders` folder
  of the data directory, in a subfolder for each GPU model and NVIDIA driver
  version, up to 4 GB each (G2714). `shader-list` beside it has the large
  programs that the guests needed, in the guest's form, at most 256 MB: a
  start fills the driver's cache from it in the background (card #3698).
  A program comes into the list after the driver has built it, and one on
  which a VM died while it filled the cache is thrown away at the next start.
  Both stay on the machine: a template, an export and a release have neither.
  Without a `gpu
  {}` the machine has no GPU, as before. The picture reaches the screen
  when the guest copies it into the boot framebuffer, so `vmlab
  screenshot` shows it. Online snapshots are refused, as for every
  accelerated GPU on vmlab-hv (GQ3); offline ones are not affected. What
  it runs (card GZ20) is Mesa's OpenGL ES driver up to OpenGL ES 3.2:
  draws with textures, blending and depth (GS1), and compute shaders with
  image writes, transform feedback, geometry shaders and tessellation
  (GS2), each of which Mesa turns into compute launches that the model
  runs. A job that uses what the model does not run yet is refused by name
  in vmlab-hv's log and aborted, and the guest sees a GPU channel error
  (the dEQP baselines of the phase's reports name them, among them Mesa's
  compute blit and layered render passes). One fault is silent: on a
  hardware host GPU a draw from a buffer that transform feedback filled
  shows nothing (GZ20-REPORT.md, F1). A `gpu {}` of an Apple M1 machine
  runs Vulkan as well (card GZ29, GS3): Mesa's Vulkan driver for the AGX
  (honeykrisp) up to Vulkan 1.3 with dynamic rendering, its textures and
  samplers read by descriptor from guest memory, compute shaders that
  write images, occlusion queries (the count copied into a buffer by the
  driver's kernel), and render passes of several attachments, layers and
  samples, suspended and resumed. What the model does not run yet is
  refused by name in the same way. The proof is GZ29's known picture
  through Vulkan, which `ci::hv-gate` compares on lavapipe with the
  picture of the same program on the host's Vulkan.
- **Profile.** `asahi` sets `agent_transport = "board-uart"`, four vCPUs,
  8 GiB and `acpi_shutdown = false`. It declares no GPU: the VM's `gpu {
  mode = "agx" }` adds it.
- **e2e.** The `asahi` scenario brings up a `j274` VM on the Mach-O of
  `hv/scripts/asahi-linux.sh`'s stage `z15` (Linux with the agent in its
  initramfs), waits for agent readiness and runs `vmlab exec` (`vm.asahi`).
  It takes the Mach-O from `VMLAB_E2E_ASAHI_M1N1` and skips without it.
  With `gpu { mode = "agx" }` (`vm.asahi.gpu`, card GZ12) it boots the
  Mach-O of stage `gz12` (`VMLAB_E2E_ASAHI_GPU_M1N1`) on the host GPU of
  `VMLAB_E2E_RENDER_NODE`, runs the GLES 2 program `gz11-scene` through
  `vmlab exec`, and compares `vmlab vm screenshot` with the reference of
  `hv/scripts/asahi-gz11-reference.sh` (`VMLAB_E2E_ASAHI_GPU_REFERENCE`)
  within GX5's tolerance. In the same machine it then runs `gz20-scene`
  (card GZ20: a compute shader, transform feedback and tessellation in
  OpenGL ES 3.2) and compares the next screenshot with the reference of
  `hv/scripts/asahi-gz11-reference.sh <dir> gz20`
  (`VMLAB_E2E_ASAHI_GPU_GZ20_REFERENCE`); it skips without any of the
  four.
- **Apple files (card #1682, macOS C2, C3, G11).** No file licensed by
  Apple is in the repository, a registry template, a release or CI,
  including a CI cache (C2). Each Apple file a build or boot of macOS on
  this machine needs is named by `hv/apple-assets/MANIFEST.toml`: what it
  is, where the user gets it, the path under `hv/apple-assets/` where the
  user puts it, the stage that reads it, and its size and sha256 as facts
  when known. Its entries today are two restore images for the Macmini9,1,
  which the user downloads from Apple: macOS 13.5 at
  `hv/apple-assets/macos/13.5/restore.ipsw` (MD1), and macOS 27.3.1 at
  `hv/apple-assets/macos/27.3.1/restore.ipsw` (a later version is a new
  entry). A template build takes both (below). A template made from a user's Apple file is local:
  it carries the mark `apple-derived`, and `template push` refuses it. git ignores the directory except `README.md`,
  `MANIFEST.toml` and `.gitignore` (C3). vmlab reads such a file at
  template build or boot into the lab's `.vmlab` cache, never into the
  checkout, and the vmlab build needs none (RA3). `just ci::apple-assets`,
  a step of `ci::check`, fails when the directory tracks anything else, when
  a tracked file anywhere has an Apple extension (`.ipsw`, `.im4p`, `.img4`,
  `.im4m`, `.trustcache`) or container signature (an IMG4, IM4P or IM4M
  header, an IPSW archive, an Apple disk image), when a workflow caches the
  directory, or when this section or the manual does not name the manifest
  and each of its paths. `scripts/release-assets.py prepare` refuses a
  release asset that is or carries such a file, and `vmlab template push`
  refuses a template holding one or a file whose size and sha256 a manifest
  entry records. A test that needs an Apple file skips, naming its manifest
  path, when the file is absent.
- **Fetching the restore image (card #1725, MD7).** The user fetches it on
  their own machine with `just apple-assets::fetch`: the manifest entry
  carries Apple's `url`, the `size` and a `sha1` (from api.ipsw.me for the
  Macmini9,1, not from Apple directly; `sha256` stays empty until a
  download has measured it). The recipe checks the free space first,
  downloads to `restore.ipsw.part` with resume, checks the size and SHA-1,
  renames it to `restore.ipsw`, makes it read-only and prints its SHA-256;
  a file already there and correct it leaves alone. The files live in
  `hv/apple-assets/` of the checkout, or in the directory that
  `VMLAB_APPLE_ASSETS` names. `just apple-assets::verify` checks a file
  that came another way, and `just apple-assets::link` links the manifest
  path of a checkout to the file in `VMLAB_APPLE_ASSETS`, for a machine
  with several checkouts. The recipes refuse to run when `CI` is set, and
  `just ci::apple-assets` fails when a workflow or a gate recipe calls them
  (C2).
- **The keys of encrypted images (card #3264, TB12, TB16).** The system
  image and the OS cryptex of macOS 27.3.1 are encrypted. Their keys are in
  the host config, `host { apple { image_key "27.3.1" "system" { key = "…" }
  } }`, one block for each release and image. The build asks no server for a
  key. It checks each key against the header of its image before it writes
  anything, and refuses a missing one by the name of the image and a wrong
  one by its field. `scripts/macos-image-keys.pl`, which the user runs on a
  Mac, gets the restore image and the keys from Apple, one key request for
  each encrypted image, and writes the file for the host config. It also finds
  `pmp_clpc_name` and, for 27.3.1, `dcp_interface` in the restore image and
  writes them into that file (card #3794). It writes a value only when exactly
  one fits. Without the first it warns, and without the second it ends with an
  error after it has written the rest.
- **macOS on the M1 (phase macos-m1, card MC14; design A1 to A7).** A
  `board = "j274"` VM or template on the profile `macos-m1` is macOS: it
  boots the macOS boot set its template carries, through vmlab-hv's boot
  stage in iBoot's place (`Boot::AppleKernelCollection`), and names no
  `m1n1`; both together are an error of validation and of `up` (A1). The
  profile (A6) is eight vCPUs, 8 GiB, the one disk on the ANS2, no display device,
  `acpi_shutdown = false` and `agent_transport = "board-uart"`: the agent
  rides the second serial port (A5, AT1), and on the guest the Apple-silicon
  agent serves on the callout node Apple's serial driver gives that port.
  A template on it starts from the user's restore image by path,
  `source "image" { path = "hv/apple-assets/macos/13.5/restore.ipsw" }`;
  vmlab downloads no Apple file, so a `url` is refused (C2). For this one
  source the path may be absolute or a link out of the template folder
  (TB15). The template's `version` names the macOS release, exactly `13.5`
  or `27.3.1`, and the build counter adds its number to it (TB14). The
  build refuses a host without enough free space before it writes anything.
  It then (A2) checks the file against the manifest entry of that release,
  first by size and then by the SHA-256 of the whole file. An image of the
  other release is refused by the names of both. It takes the J274's boot
  set out of the image as the image holds it, for sealing beside the disk.
  Of 13.5 these are four files: the kernel file
  `kernelcache.release.mac13g`, `DeviceTree.j274ap.im4p`, the static trust
  cache and the SEP firmware, each checked by the size and SHA-256 of
  `MC2-REPORT.md`. Of 27.3.1 they are six, these four and the two monitors
  (SPTM and TXM), which the build manifest in the image names with a digest
  for each. The encrypted images of 27.3.1 need their keys in the host
  config, which the build checks before the SHA-256. It then composes the
  disk
  with the disk composer of B6b (MN20): the system volume of the image's
  `OS` member kept in place, the data volume with the firmlink targets and
  the agent with its launch description, the Preboot volume with the
  files of the boot set under `restore/`, and an empty VM volume, behind a
  GPT. Without a `login` the composed disk is the template's disk, and
  no build VM boots. The
  `OS` member is a UDIF disk image (MU18), which the composer reads through
  its UDIF reader, decoding chunks as it reads, and refuses by name a chunk
  kind it does not read. A part of the composer that is not built is
  refused by its code and its card. The seal step puts the files of the
  boot set beside the disk, and the store refuses to install a macOS
  version whose staging lacks one of its release, by its name. The sealed record carries
  the mark `apple-derived` (A3), also as a file `apple-derived` beside the
  record that every read of the record honours, so no rewrite clears it; a
  template layered on a marked one inherits it. `template push` and
  `template export` refuse a marked template, and the release refuses an
  asset that holds the mark file. The refusals of A7 are by name: an
  `m1n1`, a `display`, a `gpu {}` of another mode than `agx`, a registry
  template or a `scratch` disk on a macOS VM, and an online snapshot, until
  what the GPU's renderer holds between jobs is in it and a restore of such
  a VM is proven. On a template also: a `gpu {}` without a `login` or a
  `login` without a `gpu {}`, more than one `login`, a `login` whose user or
  password the build could not make or type, a `provision`, a `playbook` or
  a `nic` without a `login`, a `variant`, a layered source, and a `version`
  that names no release. The build applies the same rules as validation.
  **`sep_session = "<path>"`** on such a VM or template of 27.3.1 (card
  #3694) names a file of the user with the fields that the SEP gives for the
  state of a session: on each line a name and one of the sources `zero`,
  `locked`, `state` and `zero-bytes`. vmlab ships no such data. The file has
  no value, and one field must be `locked`, which vmlab-hv computes, so the
  file sets no value for it. Validation checks the file, by the size, the
  count, the names and the sources, and its error names the line and the rule
  and never the content. The path may lead out of the template folder, as
  that of the restore image. The fields are kept with mode 600 in
  `sep-session` beside the disk, and go with it into the template, its clones,
  offline snapshots and freezes, and never into an archive. A VM's own file
  takes the place of its template's. Without one that request fails, and one
  line in the log of vmlab-hv names the setting. One line of the file can have
  the word `password-label` in place of a source (card #3759): its name is a
  label that the credential manager needs, and no field. Without that line
  Passwords and Keychain Access stay locked, the dialog of System Settings for
  an administrator refuses the right password (card #3848), one line in the log
  says that the label is missing, and the file is valid. A line with one of the
  words `block-kind`, `block-name`, `block-user`, `block-zero` and
  `block-zero-bytes` names a field of the answer about the password of a user
  (card #3859). Without a line for each of the five the key store makes no
  block for a password and answers as before that card: a user made in the
  machine cannot log in, the template's user can, and one line in the log
  names the setting. A machine that has such blocks on its disk needs the
  lines from then on, also for the login of the template's user.
  **With one `login` and `gpu { mode = "agx" }` the build boots macOS**
  (`template/macos_setup.rs`, card #3275). Before it composes the disk it
  asks the host for a GPU that can draw the login window, for the space and,
  with a warning, for the memory and for `pmp_clpc_name`. A build of 27.3.1
  without `dcp_interface` is refused there by the field and the script, since
  macOS would have no display. The first boot lets
  the first-boot work of macOS end and makes the declared account as an
  administrator. The second boot logs the account in once and answers the
  window for the type of the keyboard. Neither has a network. The first login
  of 27.3.1 shows pages of the setup before the desktop (card #3172). The
  build reads the screen with tesseract, which a host of such a build must
  have, brings each choice into the state that it must have and presses the
  button only when the screen shows that state: no network, no analytics, no
  FileVault, the default look of the windows. It then turns the
  download and the installation of updates off and reads the settings back. The
  search for updates stays on, since macOS 27.3.1 drops a setting against it.
  Some first-boot work of 27.3.1 does not end by itself, so the build goes on
  after 900 s and names the program that still works. macOS keeps the blank
  picture of an icon that was drawn too late, so the build looks at the Dock
  before the shutdown of that boot, and while a tile has no picture it empties
  the store of icons and has macOS draw them again, four times at most. When
  that does not help, the store stays empty and the log has a warning. A
  template with a `provision` or a `playbook` gets a third boot for them, with
  the `nic` that it declares. Each boot runs on an overlay of the disk of the last good
  boot and ends with an ordered shutdown. One that panics, ends too early or
  exceeds its limit of 50 minutes, or a machine that does not start, is thrown
  away and tried again, three tries for each boot; a failed step of the user ends the build. The limit of the
  third boot ends when the agent answers. A panic shows as a reset of the
  guest that vmlab did not ask for and that no script waited for with
  `wait_rebooted`; under the steps of the user it is one more try too. A clone starts at
  the login window. The user of the template cannot change the password in
  the guest, and the setup assistant cannot be used. In these boots alone
  vmlab-hv answers a flush of the guest before the host has synced the disk:
  the build syncs the disk after the boot, and a failed sync ends the build.
  No setting asks for that, and no VM of a lab gets it. A clone inherits no
  `gpu {}`, and a VM without one on a template with a `login` gets a
  warning. A test that needs the restore image skips,
  naming the manifest path, when it is absent (F3).
- **The network of a macOS machine (phase macos-m1, card #3277).** The one
  `nic` of a `macos-m1` machine is the Mac mini's own wired port, vmlab-hv's
  `bcm57762`, and macOS drives it with its own driver. `describe.rs` decides
  by the boot: a machine that boots the macOS boot set of its template gets
  the Broadcom port, and a `j274` machine that boots an m1n1 Mach-O keeps
  the LAN7800, so an online snapshot of a Linux guest restores as before. The
  port has the MAC of the `nic`, also in the device tree. A second `nic` is
  refused by validation, and a machine with no `nic` has no port. At the
  first handshake of the agent in a start vmlab runs `networksetup
  -detectnewhardware` in the guest (`labd/macos_network.rs`), because macOS
  asks for a lease only on a port with a network service and a disk made
  without a network has none. Shares ride SMB (§7.5). macOS guards network
  volumes by its privacy settings: the user allows each program once in a
  dialog, and the agent, so `vmlab exec` and provisions, is refused. vmlab
  does not change that setting.
- **The sound of a macOS machine (phase macos-m1, card #3429).**
  `audio = true` on a `macos-m1` VM puts vmlab-hv's USB sound device
  (`AudioDevice::Usb`, USB Audio Class 2.0, output only, 48 kHz, two
  channels of 16 bits) into port 4 of the USB hub that holds the keyboard
  and the tablet, and macOS drives it with its own driver. Its stream is the
  host node `vmlab.<lab>.<machine>` of §11. It is off by default, and the
  machine without it is the one it was. A `microphone` is refused, and so
  is `audio` on Linux on this board and on every Raspberry Pi. With no sound
  server the machine runs and nobody hears the sound, which vmlab-hv's log says
  once. A recording (§11.1) has it all the same. macOS 13.5 is tested, and a sound can still have breaks
  (`hv/docs/plans/phase-macos-m1/SOUND.md`, section 10.5).
- **The display of a macOS machine (phase macos-m1, MS6, card YC9).** The
  description's display is the board's boot framebuffer (`apple-boot-fb`),
  1024 by 768, as on every `j274` machine: the kernel writes its console
  on it, and `vmlab vm screenshot`, a recording and a viewer show it. The
  profile names no display device, and a `display` on a `macos-m1` VM, a
  template or a variant of one is refused by name (MS6): the board has no
  display device to choose. **`gpu { mode = "agx" }` on the VM brings the
  desktop (card #3019).** vmlab then describes the M1's GPU on the render
  node of the host GPU, as for Linux on this machine, and the 36
  `dcp_callbacks` and five `apple_dcp_endpoints` that Apple's display driver
  needs; no field of the lab file names them. macOS 13.5 reaches the login
  window at 1920 by 1080 and a desktop after the login, and `vmlab vm
  sendkeys`, `mouse-move`, `screenshot` and a viewer work there. The host
  needs a GPU with Vulkan 1.3: validation refuses a host with no render
  node, and vmlab-hv refuses one whose render node has no such Vulkan
  device before the guest runs. The host GPU must also import the machine's
  RAM (card #3272), as a udmabuf or by the host pointer. Validation reads
  `/dev/udmabuf` and `udmabuf.size_limit_mb`, and only where they do not
  take the RAM asks `vmlab-hv --probe-gpu-ram <render node>` whether the GPU
  takes a host pointer. With neither, validation and the start refuse the
  machine, naming the cause, the limit found, the size needed and the
  commands; a GPU that cannot be asked is a warning, and vmlab-hv's own
  import before the guest runs decides. A Linux guest runs on copies and
  gets one warning per start. What does not work: the setup of a fresh
  system ends at its third screen, since the SEP model keeps no keys, so a
  user is made through the agent; a login takes about ten minutes; the
  wallpaper and the user's picture at the login window are not drawn; there
  is no sound without `audio = true`. The rest of this paragraph is the machine as MS6 left it, the
  RAM disk of the restore image. vmlab-hv's model of the display coprocessor
  serves Apple's display driver of 13.5 as far as a first picture (the
  pass line of MS6, `hv/docs/plans/phase-macos-m1/MS6-REPORT.md`): the
  driver starts the coprocessor, a client sets the mode 1280 by 720 and
  swaps once, and the frame reaches `display.sock`. That needs three
  things: the callbacks of the description's `dcp_callbacks`, the endpoints
  of `apple_dcp_endpoints`, and the model of the GPU's coprocessor. A
  machine on `macos-m1` without a `gpu {}` has none of the lists and shows
  the boot framebuffer only. At vmlab-hv's control socket, a snapshot of that machine
  taken after the picture restores the picture, one taken before it is
  followed by the mode set and the swap in the restored machine, and a
  reset puts the boot framebuffer back. A saved emulated aarch64 CPU keeps
  PSTATE.PAN and UAO from this card on (a restore cleared both before,
  which the 13.5 kernel answered with a panic within 30 ms). The online
  snapshot refusal of A7 stays until a machine booted from its template's
  disk (MS5) has been restored.

---

## 23. Server mode

> **Unfinished.** Parts of this section are in the program. Server mode stays off
> and is marked as unfinished in the help and the manual until its first
> release. The plan and the design are in `docs/plans/server-mode/`, and
> ADR-0023 records the decision. The design has the details and the numbers.
> This section has what must hold.

A user types `vmlab` on a **client**, and the lab runs on a **server**. Clients
are Linux, and Windows through WSL. Servers are Linux with systemd. Without a
server setting everything works as in the sections before.

### 23.1 The connection

- One TCP port for all users of the server. It is closed until an administrator
  installs the port service.
- Everything between client and server goes through one connection with TLS 1.3.
  Each side checks the stored public key of the other one. There are no
  certificate authorities, and SSH is not used.
- Only the protocol of this connection has a version. When client and server
  have none in common, both say which side to update. Within the server the rule
  of one build (§3) stays.
- Small messages such as key presses go before large transfers.

### 23.2 Accounts and rights

- The **port service** runs in an account of its own without root rights. It
  finds the account of the client's key and passes the connection to the **link
  daemon** of that account. The kernel tells it whose link daemon it is.
- A paired client can do what its account can do through vmlab, and nothing in
  another account. Users do not see each other's labs.
- Only vmlab commands run, from a list that names each allowed one. It is no
  general shell. `exec`, `shell` and the scripts of a lab run code by design.
- A command gives the same output, errors and exit code as on the server. Its words,
  which can have a password, are not in the process list of the server.
- Output for the user's terminal cannot steer it, except that of `shell`.
- `vmlab console` shows a machine of the server in the native viewer of the client, or
  in a VNC viewer when the client has no native one or with `--tcp` (§11). The picture
  goes through the one connection, and the server opens no port for it. The native viewer
  gets only what changed, without loss, never more than two pictures ahead of it, and it
  draws the cursor itself. The keys, the mouse, the size of the window and
  `--clipboard` work as for a local machine (§11). Only the client asks for a clipboard,
  and `"clipboard": false` in the `server.json` of a server turns it off. What a machine with
  `audio = true` plays is heard at the client, from the native viewer, without compression
  and while a recording runs too. A machine with `microphone = true` hears the microphone
  of the client only after the user has turned it on in the menu of that window. The title
  of the window then says so, and `"microphone": false` in the `server.json` refuses it
  for a server. The server needs no graphics card for this. The bridge for a
  VNC viewer has its password and is on the loopback address of the client.
- The port service can read the traffic of all its users. Server mode is meant
  for people who trust each other and the administrator.

### 23.3 Pairing

- `vmlab server pair`, run in the account on the server, prints one command with
  the address, the fingerprint of the server's key and a one-time code. It is
  valid for 10 minutes and one time.
- The client checks the key of the server before it sends the code.
- Users list and remove their own clients, the administrator all. Removal cuts
  a live connection at once and leaves the other clients alone.
- A client that is not paired learns nothing except that a TLS server with a
  certain key is there, and if a pairing is open.

### 23.4 Files

- Nothing is copied to the server beforehand. Each host path in a lab file, a
  script or a command means the client, also `~` and absolute paths. `.vmlab`,
  templates and the host config are those of the account on the server. The state of
  a lab is in the data directory of that account, or below its `VMLAB_WORK_DIR`,
  and never in the files of the client.
- No program of the server follows a link in the files of a client, so none is led
  to a file of the server. vmlab follows the links itself, as the client would.
- The client serves only the lab folder, what the lab file names, and for the
  time of one command the paths in its arguments. It makes this list itself, and
  the server cannot make it longer. A path outside of the lab folder that the
  lab file names is served only after the user has accepted it once, on a terminal or by
  its name with `vmlab server accept`. The client enforces read-only. vmlab's own
  folders on the client are never served.
- A running lab keeps the paths that it was started with until it is down.
- A shared folder of a Linux or Windows guest is the folder of the client, in both
  directions. A change of the client is seen in the guest after about one second. The client
  enforces read-only. A `close` or `fsync` that a Linux guest has seen end well is at the
  client. For a share by SMB, which is the one of a Windows guest, this holds for each write.
- Not yet: a shared folder of a macOS guest, a volume with a host folder, a `@dev`
  workspace, and a lab in a linked git worktree on a frozen lab (§21). They are refused
  before anything starts.
- The link daemon mounts these folders with FUSE, without root rights and for
  its own account only. The mount stays until the client is removed. A mount left
  over from a crash is taken away before a new one is made.
- The client watches the folders that the server has listed, and tells it at once
  what changed. After a gap in these messages the server drops all that it knows.
  A folder that cannot be watched is asked for again after one second, and the
  user gets one warning when the limit of the system is the reason.
- Two clients of one user can both control a lab. Its files come from the client
  that started it.

### 23.5 A lost connection

- Running machines go on, and the client connects again by itself.
- An access to a file of the client waits for 20 s, which the user can change for
  each server, and then fails. When the client is back in time it goes on, also with
  open files, and no change runs twice. No program waits without an end, and no
  write that was reported as finished is lost without an error at `fsync` or `close`.
- A command that only shows something ends with the connection. One that changes
  something runs to its end on the server. An `up` that still needs a file of the client
  stops, and says which file of which client. `exec` ends, but its program goes on in the
  guest until it ends or `--timeout` is over. The message at the client says which it was.

### 23.6 Verbs

All unfinished. On the server, by the administrator: `vmlab server install`,
`uninstall`, `allow <user>`, `disallow <user>`, `new-key`. On the server, by a
user: `pair`, `clients`, `remove <client>`. On the client: `add`, `list`,
`use <server>`, `accept`, `forget <server>`. On both: `status`. The server of a command is
the first match of `--server`, `VMLAB_SERVER` and the choice for the lab folder. The
choice is in the user's own settings (`~/.config/vmlab/servers/labs.json`) and never in
`vmlab.wcl`. A command that cannot run on a server yet is refused, and never runs on the
client without a word. Not yet: `worktree`, `app` and `dev`. Never, with
the reason in the message: `debug gdb`, `lab move` and `template build --file`. `jrhi` and
`server` itself run on the client. All other commands run on the server. Section 8.4 of the
design has the list.

`doctor`, `fastpath` and `usb` mean the server when one is chosen, and say so. `template` means
the store and the logins of the account on the server.

`new-key` gives the server a new key. It ends all connections, and each client has to pair
again. With `pair --replace <client>` it keeps its labs.

`install` sets the port service up as a system service that starts with the machine, once,
after it has named each file, account and unit, and changes no firewall. `uninstall` takes
it back, and run by a user it takes back the units of that account. `allow` lets an
account start without a login, and the first `pair` writes and starts its user units. Where the unit `vmlab-daemon.service` of the machine is installed (§3.1), `pair` uses it for a member of the group `vmlab`, and it replaces the one that an older version wrote into the home.

### 23.7 Non-goals

USB devices of the client, a folder of the server or a guest that opens on the
client, a synced copy of shared folders, roles and shared labs, a shared
template store, native clients for Windows or macOS, and one lab over several
servers.

### 23.8 Port forwards

- A forward of a lab that a client has started (§9.8, §18 `port {}`, `seg.forward`) opens
  on that client, for TCP and UDP. Its `bind` and `host_port` mean the client. The server
  opens no port for it.
- It stays open after `up` has ended, for as long as the lab runs. A cut ends its
  connections with a reset. The port stays, and works again when the client is back. An
  automatic port keeps its number.
- The client opens only what its own lab file asks for, and, for a script, ports of its
  loopback address from 1024 on.
- A port that another program of the client has is named with the reason by `up`,
  `vm start`, `port` and `status`. It stops no lab, and it opens when it is free.
- In WSL a program of Windows reaches a TCP forward at `127.0.0.1`. When a program of Windows
  has the port already, it counts as taken.
