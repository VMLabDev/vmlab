# vmlab CLI: machine-level verbs

Per-machine commands: `vm`, `machine`, `container`, `exec`, `shell`, `app`, `console`, `record`, `cp`, `clipboard`, `usb`, `snapshot`, `dev`. Lab-level verbs (`up`, `down`, `destroy`, `status`, `validate`, `lab`) are in cli-lab.md.

Machine references take the form `[lab/]name`. A bare name resolves against the lab in the current directory and starts the lab daemon if none is running. The qualified form addresses a lab already running, from any directory, and never starts one; it fails with `lab "<name>" is not running` otherwise. A malformed reference such as `lab/` is refused before anything is contacted. Exceptions are noted per verb (`console` and `dev sync` never start a daemon).

## vmlab vm

Controls one VM at a time: power, IP address, and display-driven interaction (screenshot, input, OCR, template matching — see snapshots-vision.md; the Jarrah Machine handle offers the same surface to scripts, see jarrah-machine-api.md).

```sh
vmlab vm <COMMAND>
```

| Subcommand | Meaning |
| --- | --- |
| `start` | Start one VM. |
| `ip` | Print a VM's IP address (defaults to the first NIC with a lease). |
| `stop` | Stop one VM (graceful ladder; `--force` to kill). |
| `restart` | Restart one VM. |
| `destroy` | Destroy one VM: stop it and delete its clone (config retained). |
| `screenshot` | Capture a running VM's screen to a PNG file. |
| `sendkeys` | Send a key chord (e.g. `ctrl-alt-delete`). |
| `mouse-move` | Move the mouse pointer to absolute screen coordinates. |
| `click` | Click a mouse button, optionally first moving to x,y. |
| `drag` | Press, drag from x1,y1 to x2,y2, and release the left button. |
| `ocr` | OCR the screen (optionally a region). |
| `find-image` | Search the screen for a template image. |
| `-h`, `--help` | Print help. |

The power subcommands and `ip` accept a container name too and behave the same; `vmlab container` is the same request under the other noun. The display subcommands need a framebuffer, which a container never has, so on a container they fail with `unsupported`.

### vmlab vm start

```sh
vmlab vm start [--record <VM=PATH>]... <VM>
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The VM, as `[lab/]name`. |
| `--record <VM=PATH>` | Record the VM's console to `PATH` from the first frame of the boot; the recording outlives the verb (`vmlab record` below). |
| `--fps`, `--size`, `--compress-idle[=SECS]`, `--timeline`, `--max-duration`, `--no-audio` | Recording options (`vmlab record` below). |
| `-h`, `--help` | Print help. |

Starts one VM without running the lab's `up` plan: no dependency waves, no provision scripts, no playbooks. Any deferred download the VM needs runs first with progress on the terminal, then the host binaries are checked, then the VM boots. A VM whose clone does not exist yet gets one created from its template. A VM that is already running is left alone. A `suspended` VM, one whose guest put itself to sleep (ACPI S3), is woken with QMP `system_wakeup` instead: no second QEMU, no agent refresh, and the verb returns once the guest runs again, emitting `vm.woken` with `cause = start`. Otherwise the verb returns once the VM has booted, without waiting for its agent, and prints nothing on success.

A clone that has not finished its template's first-boot script runs it here, exactly as under `vmlab up`: the script, then any agent refresh, then readiness. That is a new clone, or one whose `.vmlab/vms/<vm>/firstboot.done` is missing (an earlier first boot failed, or the file was deleted). The verb prints the script's output and returns once the VM is ready, or fails with the script's error and leaves the VM running. `vm restart` and Jarrah's `start()`/`restart()` do the same. One first boot runs at a time per machine: a second starter, or a first-boot script restarting its own guest, leaves it to the run under way.

Like `up`, it first brings the daemon onto the lab file on disk (cli-lab.md, "`up` always runs the lab file"): replaced when nothing runs, else reloaded machine by machine. A running VM a reload left pending says so (`<vm>: pending — …`) and keeps its old declaration; a stopped pending one is rebuilt before it boots.

### vmlab vm ip

```sh
vmlab vm ip [OPTIONS] <VM>
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The VM, as `[lab/]name`. |
| `--nic <NIC>` | Report this NIC's address instead of the first one. |
| `-h`, `--help` | Print help. |

Asks the guest agent for its interfaces, matches them to the VM's NICs by MAC address and prints one IPv4 address followed by a newline. With no `--nic` it is the first NIC that holds an address, in declaration order. `--nic` takes a zero-based index into the VM's `nic {}` blocks and reports that NIC's address, failing with `no IPv4 address reported by agent` if that NIC has none. The VM must be running with its agent answering; a VM still booting fails the same way.

### vmlab vm stop

```sh
vmlab vm stop [OPTIONS] <VM>
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The VM, as `[lab/]name`. |
| `--force` | Hard kill instead of the graceful ladder. |
| `-h`, `--help` | Print help. |

Stops one VM through the graceful ladder: a shutdown through the guest agent, then an ACPI power-down, then a clean emulator quit (QMP `quit`, which flushes the disk caches), then a hard kill, each with a timeout (the rungs and timeouts are `vmlab down`'s, in cli-lab.md). `--force` kills QEMU at once. Unlike `down`, this stops only the named VM; machines that depend on it keep running. A VM that is already stopped is a no-op. Nothing is printed on success.

### vmlab vm restart

```sh
vmlab vm restart [--record <VM=PATH>]... <VM>
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The VM, as `[lab/]name`. |
| `--record <VM=PATH>` | Record the VM's console to `PATH` from the first frame of the new boot. A VM already recording is a `conflict`; its recording follows the restart on its own. |
| `--fps`, `--size`, `--compress-idle[=SECS]`, `--timeline`, `--max-duration`, `--no-audio` | Recording options (`vmlab record` below). |
| `-h`, `--help` | Print help. |

Stops the VM through the graceful ladder, waits up to 60 seconds for it to settle as stopped, and boots it again. The clone is kept, so the guest comes back with its disk state, and runs its first-boot script only if the clone has not finished one (`vm start` above). Port forwards that target the VM are re-installed by the daemon when it gets a new lease. A VM that does not settle in time fails with `<name> did not stop for restart`. A VM a reload left **pending** (cli-lab.md) is rebuilt from the current lab file between the stop and the start, and the verb prints `<vm>: rebuilt from the new declaration`; this is how a running machine picks up an edit. `container restart` is the same.

With `--record`, `start` and `restart` boot the VM paused, attach the recorder, then let it continue, so the video opens on the firmware's first frame; the verb prints `recording <vm> to <path>` once the VM is up. A `--record` for a VM that was already running records it from now; one whose VM failed to start fails the verb with `machine X did not start, so its recording was not started`.

### vmlab vm destroy

```sh
vmlab vm destroy <VM>
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The VM, as `[lab/]name`. |
| `-h`, `--help` | Print help. |

The per-machine form of `vmlab destroy`. The workspace syncer for it is stopped, the VM is force-stopped and its clone, runtime directory, snapshots, workspace sync ledger and any agent-repair divergence are deleted. The VM stays declared in the lab file, so a later `vmlab up <vm>` re-creates it from the template and runs its first-boot script again. The rest of the lab keeps running. Prints `vm "<name>" destroyed`.

Warning — snapshots go with the clone: a VM's snapshots live inside its qcow2 clone. `vmlab vm destroy` deletes them along with the disk, and nothing restores them.

### vmlab vm screenshot

```sh
vmlab vm screenshot <VM> <PATH>
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The VM, as `[lab/]name`. |
| `<PATH>` | Output PNG path. |
| `-h`, `--help` | Print help. |

Captures the VM's framebuffer to a PNG. A relative path is made absolute against your current directory before it is sent, because the daemon writes the file and has a working directory of its own. The path written is printed on success. The VM must be running.

### vmlab vm sendkeys

```sh
vmlab vm sendkeys <VM> <CHORD>
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The VM, as `[lab/]name`. |
| `<CHORD>` | The key chord, e.g. `ctrl-alt-delete`. |
| `-h`, `--help` | Print help. |

Presses and releases one chord on the VM's virtual keyboard, in the same spelling the Jarrah `send_keys` call accepts: key names joined with `-`. To type a string rather than a chord use a script and the `type` call (see snapshots-vision.md). Nothing is printed on success.

### vmlab vm mouse-move

```sh
vmlab vm mouse-move <VM> <X> <Y>
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The VM, as `[lab/]name`. |
| `<X>`, `<Y>` | Absolute screen coordinates, in pixels from the top-left corner. |
| `-h`, `--help` | Print help. |

Moves the pointer to an absolute position on the guest screen without clicking. Nothing is printed on success.

### vmlab vm click

```sh
vmlab vm click [OPTIONS] <VM> [X] [Y]
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The VM, as `[lab/]name`. |
| `[X]`, `[Y]` | Move here before clicking. Omit both to click at the current position. |
| `--button <BUTTON>` | Button to click: `left`, `right` or `middle`. Default `left`. |
| `-h`, `--help` | Print help. |

Clicks one button, moving the pointer first when coordinates are given. Giving only one of `X` and `Y` is refused with `click coordinates need both x and y` before anything is contacted. Nothing is printed on success.

### vmlab vm drag

```sh
vmlab vm drag <VM> <X1> <Y1> <X2> <Y2>
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The VM, as `[lab/]name`. |
| `<X1>`, `<Y1>` | Where the left button is pressed. |
| `<X2>`, `<Y2>` | Where it is released. |
| `-h`, `--help` | Print help. |

Presses the left button at the first point, moves to the second and releases. Nothing is printed on success.

### vmlab vm ocr

```sh
vmlab vm ocr [OPTIONS] <VM>
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The VM, as `[lab/]name`. |
| `--region <X> <Y> <W> <H>` | Restrict to a region: x y w h. |
| `--scale <SCALE>` | Upscale the frame this many times before reading it, 1 to 4. Default 3; 1 reads it at its own size. |
| `--layout <LAYOUT>` | Page segmentation: `block` (consoles, dialogs), `sparse` (desktops, lock screens), `line` (one line), `auto` (tesseract's page analysis). Default `block`. |
| `-h`, `--help` | Print help. |

Runs OCR over the current screen, or over the rectangle `--region` names, and prints the recognised text followed by a newline. The four region values are separate arguments; negative values are clamped to 0. A scale outside 1 to 4 or an unknown layout is refused before any daemon is contacted. The recogniser, its options and its limits are in snapshots-vision.md.

### vmlab vm find-image

```sh
vmlab vm find-image [OPTIONS] <VM> <IMAGE>
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The VM, as `[lab/]name`. |
| `<IMAGE>` | Template image path (PNG/PPM). |
| `--threshold <THRESHOLD>` | Match threshold 0.0–1.0. Default 0.9. |
| `--region <X> <Y> <W> <H>` | Restrict the search to a region: x y w h. |
| `-h`, `--help` | Print help. |

Searches the screen for the template image and prints the best match as one line, `x=.. y=.. w=.. h=.. score=.. center=x,y`. The image path is resolved on the host before the request is sent, so a missing file is refused with `reference image <path>` and no daemon is contacted. When nothing scores at or above the threshold the verb prints `no match` on stderr and exits 1, which makes it usable as a condition in a shell loop.

### Examples

Restart a VM and wait for it to get an address:

```sh
vmlab vm restart client01
until vmlab vm ip client01 2>/dev/null; do sleep 5; done
```

Log in on a Windows console from the shell:

```sh
vmlab vm sendkeys client01 ctrl-alt-delete
vmlab vm screenshot client01 /tmp/login.png
vmlab vm ocr client01 --region 0 400 1024 200
vmlab vm ocr client01 --layout sparse
```

Wait for a button to appear, then click it:

```sh
until out=$(vmlab vm find-image client01 ./ok-button.png); do sleep 2; done
center=${out##*center=}
vmlab vm click client01 ${center%,*} ${center#*,}
```

### Exit status

0 on success. Exit 4 (`not_found`) means the lab declares no VM by that name, for `stop`, `ip` and every display subcommand. Exit 6 (`unsupported`) means the machine has no display, which is every container. `start`, `restart` and `destroy` exit 1 (`failed`) on an unknown name and on any boot, stop or disk failure; the other subcommands exit 1 on a VM that is not running, an agent that does not answer, or a local problem such as an unreadable image or an unreachable lab. `find-image` exits 1 on no match. Exit 5 (`conflict`) means the supervisor tracks a lab with this name from another directory. A usage error, including a bad `--button` value, exits 2.

## vmlab machine

Asks a machine, VM or container, what it can do and how it is doing, and holds the one verb that changes a running machine's guest agent in place. Both kinds answer the same commands.

```sh
vmlab machine <COMMAND>
```

| Subcommand | Meaning |
| --- | --- |
| `capabilities` | What a machine can do beyond the universal commands, probed live: a display, a console log, in-place reboot, a healthcheck, and whichever features its agent negotiated. |
| `stats` | Latest guest metrics: CPU, memory and mounted filesystems. |
| `repair-agent` | Push the agent this vmlab ships into a running machine, and mark that machine diverged. |
| `-h`, `--help` | Print help. |

Each subcommand renders a report for a person by default and prints the daemon's payload as pretty JSON under `--json`.

### vmlab machine capabilities

```sh
vmlab machine capabilities [OPTIONS] <MACHINE>
```

| Option | Meaning |
| --- | --- |
| `<MACHINE>` | The machine, as `[lab/]name`. |
| `--json` | Emit the raw JSON instead of a report. |
| `-h`, `--help` | Print help. |

Reports what this machine can serve, probed live rather than inferred from its kind, one line per capability:

| Line | Meaning |
| --- | --- |
| `kind` | `vm` or `container`. |
| `display` | `yes` when the machine has a framebuffer, so the display subcommands of `vmlab vm` and the console work. |
| `console log` | `yes` when a console log is readable from the host, as `vmlab container logs` reads it. |
| `reboot` | `yes` when the guest can reboot in place and come back. |
| `healthcheck` | `yes` when the machine declares a healthcheck, so its status carries a verdict. |
| `agent` | The features the agent negotiated at handshake, comma-separated, or `-` when no agent is answering. |

Agent features come from a live handshake, so a machine that is up but not yet answering reports `-`, which reads differently from a feature list that lacks something. An agent that restarted inside the guest is handshaken again, so the list is the running agent's. The possible features are `terminal`, `exec`, `fileops`, `tail`, `metrics`, `clipboard`, `clipboard_reply`, `eventlog`, `watch`, `app_waypipe`, `app_x11` and `app_rdp`. `clipboard_reply` means the agent answers every clipboard request, so `vmlab clipboard` can confirm a copy and report a refusal at once. The workspace syncer needs `watch` and `fileops` (dev-machines.md); `vmlab app run` needs the `app_*` feature of its protocol.

### vmlab machine stats

```sh
vmlab machine stats [OPTIONS] <MACHINE>
```

| Option | Meaning |
| --- | --- |
| `<MACHINE>` | The machine, as `[lab/]name`. |
| `--json` | Emit the raw JSON instead of a report. |
| `-h`, `--help` | Print help. |

Prints the guest's latest metrics: a `cpu` line as a percentage, a `host cpu` line, a `memory` line as `used / total (pct%)`, and one `disk <mount>` line per mounted filesystem in the same form. Sizes are rendered in binary units; a filesystem whose total the guest has not reported shows only the used figure. The agent is given 10 seconds to answer.

The two CPU figures measure different things. `cpu` is the guest's own figure from the agent: how busy all of the guest's CPUs were over the last two-second sample. `host cpu` is the QEMU process on the host, measured over one second during the read: every vCPU thread plus device emulation, as a share of one host core. A busy machine with two vCPUs reads `100.0%` and about `200% of one core`. The `host cpu` line is left out when the daemon has no emulator process to read.

Reading is not free of side effects. It subscribes the daemon's sampler, so a machine nothing had asked about starts being sampled every two seconds from the first read; that first read waits for one full sample. The JSON form carries `cpu_pct`, `host_cpu_pct` (`null` with no emulator process), `mem_used`, `mem_total` and a `disks` array of `mount`, `used` and `total`, all in bytes.

### vmlab machine repair-agent

```sh
vmlab machine repair-agent [OPTIONS] <MACHINE>
```

| Option | Meaning |
| --- | --- |
| `<MACHINE>` | The machine, as `[lab/]name`. |
| `--json` | Emit the raw JSON instead of a report. |
| `-h`, `--help` | Print help. |

Pushes the agent binary this `vmlab` ships into a running machine over the machine's own agent channel, restarts the agent, and records the machine as **diverged**. The agent normally enters a machine once, when its template is built, and the template's sealed `agent_version` describes every clone of it. After a repair that is no longer true for this clone, so `vmlab status` shows `diverged=yes` under `-v` until the disks are destroyed. It is how you push a new agent into a machine that is already running. `vmlab up` and `vmlab vm start` run the same push by themselves when a VM's agent stamp differs from the shipped one (printing `agent: updated "<vm>" (<old> → <new>)`), unless the lab file sets `agent_update = false`. Rebuilding the template is the other remedy and the one that keeps "same template, same machine" true.

The report says what landed and what the machine now is: `pushed <version> to <path> on "<machine>"`, then `agent <version> answering`, then `"<machine>" is now diverged from its template — vmlab vm destroy + vmlab up with agent_update = false puts it back on the sealed agent`. The JSON form carries `machine`, `pushed`, `installed_at`, `agent_version` and `features`.

The machine must be running with its agent answering, and that agent must serve `fileops`, because the binary rides the agent's own file vocabulary. An agent too old to serve it cannot be replaced this way at all; the verb refuses and names the rebuild as the only remedy.

Meaningless on a container: a lab container's agent lives in the initramfs guest asset this host installed, not in anything the container boots, so it already tracks the vmlab you are running and cannot go stale. The verb refuses and says so instead of pushing anything. Refreshing it means reinstalling the guest asset.

### Examples

Check which features a machine's agent serves:

```sh
vmlab machine capabilities dev01
```

```sh
kind         vm
display      yes
console log  yes
reboot       yes
healthcheck  no
agent        terminal, exec, tail, metrics, clipboard
```

Watch memory on a build box:

```sh
watch -n 2 vmlab machine stats buildbox
```

Push the current agent into a running machine while iterating on it, without rebuilding the template:

```sh
vmlab machine repair-agent dev01
```

### Exit status

0 on success. Exit 4 (`not_found`) means the lab declares no machine by that name. A machine that is not running, an agent that does not answer or lacks the `metrics` feature, a push that fails, and a repair attempted on a container all exit 1 (`failed`). Exit 5 (`conflict`) means the supervisor tracks a lab with this name from another directory. A usage error exits 2.

## vmlab container

Controls one lab container at a time: its lifecycle, a command or a shell inside it, its console log and its IP address. A lab container runs as a micro-VM, so the power subcommands are the same requests `vmlab vm` makes under the other noun. See containers.md.

```sh
vmlab container <COMMAND>
```

| Subcommand | Meaning |
| --- | --- |
| `start` | Start one container. |
| `stop` | Stop one container (graceful ladder; `--force` to kill). |
| `restart` | Restart one container. |
| `destroy` | Destroy one container: stop it and delete its scratch state (config retained). |
| `exec` | Run a command inside the container via the agent. |
| `logs` | Tail or dump a container's console log (kernel + stdout/stderr). |
| `ip` | Print a container's IP address. |
| `shell` | Attach an interactive shell inside the container (Ctrl-] to detach). |
| `-h`, `--help` | Print help. |

### vmlab container start

```sh
vmlab container start <CONTAINER>
```

| Option | Meaning |
| --- | --- |
| `<CONTAINER>` | The container, as `[lab/]name`. |
| `-h`, `--help` | Print help. |

Starts one container without running the lab's `up` plan. The image is pulled first if it is still pending, with progress on the terminal, then the host binaries are checked and the micro-VM boots. When the container declares volumes the bundled SMB server is started so they can mount. A container that is already running is left alone. Nothing is printed on success.

### vmlab container stop

```sh
vmlab container stop [OPTIONS] <CONTAINER>
```

| Option | Meaning |
| --- | --- |
| `<CONTAINER>` | The container, as `[lab/]name`. |
| `--force` | Hard kill instead of the graceful ladder. |
| `-h`, `--help` | Print help. |

Stops one container through its ladder. The first rung asks the container's init over the control channel to signal the entrypoint and power off once it exits, waiting the image's stop grace (default 10 seconds) plus 15 seconds. The second rung is a shutdown through the guest agent, and the last a hard kill. `--force` kills at once. Only the named container stops; its dependents keep running. Nothing is printed on success.

### vmlab container restart

```sh
vmlab container restart <CONTAINER>
```

| Option | Meaning |
| --- | --- |
| `<CONTAINER>` | The container, as `[lab/]name`. |
| `-h`, `--help` | Print help. |

Stops the container gracefully, waits up to 60 seconds for it to settle, and boots it again. Its scratch overlay is kept, so files written since the last `destroy` survive. Nothing is printed on success.

### vmlab container destroy

```sh
vmlab container destroy <CONTAINER>
```

| Option | Meaning |
| --- | --- |
| `<CONTAINER>` | The container, as `[lab/]name`. |
| `-h`, `--help` | Print help. |

Force-stops the container and deletes its scratch overlay, runtime directory and snapshots. Named volumes are lab-scoped and survive until `vmlab destroy`. The container stays declared, so a later `vmlab up <container>` re-creates it from the image. Prints `container "<name>" destroyed`.

### vmlab container exec

```sh
vmlab container exec [OPTIONS] <CONTAINER> [-- <CMD>...]
```

| Option | Meaning |
| --- | --- |
| `<CONTAINER>` | The container, as `[lab/]name`. |
| `[CMD]...` | Command and arguments, after `--`. |
| `--timeout <SECS>` | Seconds to wait for the command to finish. Default 120. |
| `--user <LOGIN>` | Run as this login: the label a `login {}` block declares, or the account name as an alias. Defaults to the machine's default login; `SYSTEM` (Windows) or `root` (Linux) is the agent identity. |
| `--password <PASSWORD>` | Password for an account the lab file does not declare, or one whose declared password has been rotated. Requires `--user`. |
| `-h`, `--help` | Print help. |

Runs one command inside the container through the guest agent, the container spelling of `vmlab exec`. It streams stdout and stderr separately as they arrive and returns the command's exit code. Without a command the verb refuses with `nothing to execute — usage: vmlab container exec <container> -- <cmd> [args...]`.

Who the command runs as follows the login ladder in logins.md: `--user` first, then the container's default `login {}`, then the agent identity, `root`. A container has no PAM, so a declared login is entered by `setuid`, the container identity floor. A login that cannot be resolved fails naming both the account and the machine.

### vmlab container logs

```sh
vmlab container logs [OPTIONS] <CONTAINER>
```

| Option | Meaning |
| --- | --- |
| `<CONTAINER>` | The container, as `[lab/]name`. |
| `-f`, `--follow` | Keep following. |
| `-n`, `--lines <LINES>` | Lines of history to show. Default 100. |
| `-h`, `--help` | Print help. |

Prints the tail of the container's console log, which carries the micro-VM's kernel messages and the entrypoint's stdout and stderr. With `--follow` the tail is printed and then the daemon polls the log every half second and streams what was appended, until you press Ctrl-C or the container stops. An empty log prints nothing. The log is read from the host, so it works while the container is stopped and needs no agent.

### vmlab container ip

```sh
vmlab container ip <CONTAINER>
```

| Option | Meaning |
| --- | --- |
| `<CONTAINER>` | The container, as `[lab/]name`. |
| `-h`, `--help` | Print help. |

Prints the first IPv4 address the guest agent reports on one of the container's NICs. The container must be running with its agent answering.

### vmlab container shell

```sh
vmlab container shell [OPTIONS] <CONTAINER>
```

| Option | Meaning |
| --- | --- |
| `<CONTAINER>` | The container, as `[lab/]name`. |
| `--user <LOGIN>` | Run as this login: the label a `login {}` block declares, or the account name as an alias. Defaults to the machine's default login; `root` is the agent identity. |
| `--password <PASSWORD>` | Password for an account the lab file does not declare, or one whose declared password has been rotated. Requires `--user`. |
| `-h`, `--help` | Print help. |

Opens an interactive terminal inside the container over the agent's virtio-serial channel, so it works with no guest network. Every attach opens a fresh session at your terminal's current size, and resizes follow the local window. The local terminal goes raw; `Ctrl-]` detaches, as in `telnet`. The banner `connected to "<name>" — escape character is ^]` is printed on connect. Identity is resolved the same way as for `exec`.

### Examples

Run a health probe inside the mixed-lab web container:

```sh
vmlab container exec web -- wget -qO- http://localhost/
```

Watch the entrypoint start up:

```sh
vmlab container logs -f -n 20 web
```

Open a shell as the dev login on the dev-container example's container:

```sh
vmlab container shell dev-container/dev01 --user dev
```

### Exit status

0 on success. `exec` exits with the guest command's own exit code when it is non-zero. Exit 4 (`not_found`) means the lab declares no container by that name, for `stop`, `exec`, `logs`, `ip` and `shell`. Exit 6 (`unsupported`) is what `logs` answers on a machine with no console log. `start`, `restart` and `destroy` exit 1 (`failed`) on an unknown name and on any boot, stop or disk failure; every subcommand exits 1 on a container that is not running, an agent that does not answer, a login that cannot be resolved, or a lab that cannot be reached. Exit 5 (`conflict`) means the supervisor tracks a lab with this name from another directory. A usage error, including `--password` without `--user`, exits 2.

## vmlab exec

Runs one command inside a guest through the vmlab agent and mirrors its standard output, standard error, and exit code. It rides the agent's virtio-serial channel, so it works on a machine with no guest network. A VM and a container answer the same request; `vmlab container exec` is the same verb under the container noun.

```sh
vmlab exec [OPTIONS] <VM> [-- <CMD>...]
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The machine, as `[lab/]name`. |
| `[CMD]...` | Command and arguments, after `--`. |
| `--timeout <SECS>` | Seconds to wait for the command to finish. Default: 120. |
| `--user <LOGIN>` | Run as this login: the label a `login {}` block declares, or the account name as an alias. Default: the machine's default login. `SYSTEM` on Windows or `root` on Linux is the agent identity. |
| `--password <PASSWORD>` | Password for an account the lab file does not declare, or one whose declared password has been rotated. Requires `--user`. |
| `-h`, `--help` | Print help. |

The first word after `--` is the program and the rest are its arguments; nothing is passed through a shell, so quote and glob on the host side or invoke a shell explicitly. The command is refused locally when nothing follows `--`. Standard output goes to the terminal's standard output and standard error to its standard error, so the two can be redirected separately.

Which account the command runs as follows the login ladder in logins.md. On a machine that declares a `login {}`, the command runs as that login rather than as the agent, so writing into a system directory starts failing where it used to work. `--user SYSTEM` or `--user root` is the old behaviour, spelled out. `--user` also accepts an account the lab file never declared when `--password` is given. A logon that cannot be minted fails naming the account and the machine.

When the command has not exited by `--timeout`, the daemon stops waiting and reports the timeout as a failure. A guest exit code other than zero becomes this command's exit status, so a script can test the guest command's result directly.

`vmlab exec` streams standard output and standard error as they arrive, even when you redirect them to a file or pipe. If their combined size exceeds 64 MiB, the daemon stops the command and reports the limit. You may already have received part of the output when the command exceeds the limit or times out.

```sh
vmlab exec dc01 -- powershell -NoProfile -Command "Get-Service ntds | Select Status"
vmlab exec --user admin dc01 -- cmd /c whoami
vmlab exec --timeout 600 nix01 -- nix-build default.nix
```

Exit status is 0 when the guest command exits 0, and the guest's own exit code otherwise. `not_found` (4) means the lab declares no machine by that name. `failed` (1) covers a machine that is not running, an agent that does not answer, a login that cannot be minted, and a timeout. An empty command exits 1 before any request is sent.

## vmlab shell

Attaches an interactive shell inside a machine over the vmlab agent's virtio-serial channel. No guest network is involved. Every attach opens a fresh terminal session, so several shells on one machine are independent. `vmlab container shell` is the same verb under the container noun.

```sh
vmlab shell [OPTIONS] <VM>
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The machine, as `[lab/]name`. |
| `--user <LOGIN>` | Run as this login: the label a `login {}` block declares, or the account name as an alias. Default: the machine's default login. `SYSTEM` on Windows or `root` on Linux is the agent identity. |
| `--password <PASSWORD>` | Password for an account the lab file does not declare, or one whose declared password has been rotated. Requires `--user`. |
| `-h`, `--help` | Print help. |

The command reads the terminal's size, asks the lab daemon to open an agent terminal at that size under the chosen login, and connects the terminal to the unix socket the daemon exposes for the session. It prints `connected to "<machine>" — escape character is ^]` and then hands the terminal over: keystrokes go to the guest, and a resize on the host is forwarded to the session. The shell is a PTY on Linux and a ConPTY on Windows.

Ctrl-] detaches and leaves the guest shell to end on its own. Exiting the guest shell ends the session and returns to the prompt. The identity is the machine's default `login {}` when it declares one and the agent's own identity otherwise (logins.md); `--user` and `--password` behave as they do for `vmlab exec`.

```sh
vmlab shell nix01
vmlab shell --user admin dc01
```

`vmlab shell` returns the guest shell's exit code. For example, typing `exit 37` returns 37. Detaching with Ctrl-] returns 0. `not_found` (4) means the lab declares no machine by that name. `failed` (1) covers a machine that is not running, an agent that does not answer, and a login that cannot be minted.

## vmlab app

Shared apps: one guest program's windows on the host desktop, beside the host's own windows, with no VNC console. One subcommand, `run`. The windows ride the guest family's own window protocol over the agent's virtio-serial channel, so no guest network and no port is involved. VMs and containers both answer. Nothing in the lab file declares a shared app, and Jarrah has no call for it: scripts run in the headless lab daemon.

### vmlab app run

```sh
vmlab app run [OPTIONS] <MACHINE> [-- <CMD>...]
```

| Option | Meaning |
| --- | --- |
| `<MACHINE>` | The machine, as `[lab/]name`. |
| `[CMD]...` | The program and its arguments, after `--`. No guest shell is involved. |
| `--via <VIA>` | The window protocol: `waypipe`, `x11` or `rdp`. Default: chosen from the guest family and this desktop session. |
| `--detach` | Hand the session to a background helper and return at once. |
| `--clipboard` | Share this desktop's clipboard with the guest, both ways, for an RDP session. Without it the guest neither reads nor sets it. The other protocols ignore it. |
| `--cwd <DIR>` | Guest working directory for the program. |
| `--user <LOGIN>` | Run as this login: the label a `login {}` block declares, or the account name as an alias. Default: the machine's default login. `SYSTEM` on Windows or `root` on Linux is the agent identity. |
| `--password <PASSWORD>` | Password for an account the lab file does not declare, or one whose declared password has been rotated. Requires `--user`. |
| `-h`, `--help` | Print help. |

The guest family comes from the machine's effective profile: a name starting with `windows` is Windows, `macos` is macOS, everything else (containers included) is Linux. A macOS guest is refused before anything else: ``` `{machine}` is a macOS guest: shared apps are not supported on macOS guests — vmlab carries waypipe and X11 from Linux guests and RDP RemoteApp from Windows ones, and macOS serves none of them; use `vmlab console` for its desktop ```. The host session comes from the command's own environment: `WAYLAND_DISPLAY` set is Wayland, else `DISPLAY` set is X11, else it refuses with `no graphical session: neither WAYLAND_DISPLAY nor DISPLAY is set`. Run it from a terminal inside the desktop session. The daemon opens the agent session and hands the CLI two private unix sockets, and the CLI runs the host end against them: `waypipe client`, a proxy to the X server, or FreeRDP. The host end lives in the CLI because only a process inside the desktop session reaches the compositor or the X server, and the lab daemon stays headless. A container's sockets live inside its root filesystem, where the program can reach them.

| Guest | Host session | Protocol | Guest needs | Host needs |
| --- | --- | --- | --- | --- |
| Linux | Wayland | waypipe | `waypipe` on the login's `PATH`, built with lz4, and `/bin/sh` | `waypipe` |
| Linux | Wayland, host without waypipe | X11 through Xwayland | nothing | `DISPLAY` set |
| Linux | Wayland, guest without waypipe, host config `app_x11_fallback = true` | X11 through Xwayland | nothing | `DISPLAY` set |
| Linux | X11 | X11 | nothing | the X server |
| Windows | Wayland or X11 | RDP RemoteApp | Pro, Enterprise, Education or Server edition | FreeRDP 3: `xfreerdp3`, then `xfreerdp`, on `PATH` |

The host config keys `waypipe` and `freerdp` name the host binaries instead (host-profiles.md); the CLI reads them itself, so no restart is needed. waypipe → X11 is the only automatic fallback; it prints the reason on stderr followed by `; falling back to X11 through Xwayland`. A host without waypipe falls back by itself. A guest without waypipe falls back only with `app_x11_fallback = true` in the host config, because the guest answers that question and X11 gives the guest program access to the host's X server; without the setting the refusal ends in ``; X11 gives the guest program access to this desktop's X server, so vmlab does not fall back to it on the guest's word: pass `--via x11`, or set `app_x11_fallback = true` in config.wcl``. `--via` never falls back, and a protocol the guest family cannot serve is refused by name. Prefer waypipe on Wayland: X11 has no compression, and a program without an X11 backend does not run under it. Both waypipe ends run with `--compress lz4`, because a client and server that disagree on compression refuse each other, so a guest waypipe built without lz4 cannot serve a session.

Identity follows logins.md exactly as for `exec`. The waypipe check runs as the same identity, because the `PATH` that matters is that login's. RDP cannot log on as the agent identity, so a Windows machine needs a `login {}` with a password or `--user`/`--password`. At the start of each RDP session the agent prepares Windows: it turns Remote Desktop on, allows unlisted RemoteApp programs (the `fAllowUnlistedRemotePrograms` policy and `TSAppAllowList`'s `fDisabledAllowList`), adds the account to Remote Desktop Users unless it is an administrator, and starts TermService, changing each only where it differs and leaving it changed. RDP traffic reaches the guest's own `127.0.0.1:3389` from the agent, so no firewall rule is touched. FreeRDP gets the credentials on stdin and `--cwd` as the `/app` working directory; an argument FreeRDP's `/app` parser would alter, such as one with an apostrophe, is refused.

On a client edition of Windows, and on Server while "Restrict each user to a single session" is on (its default), the RDP logon disconnects the same account's console session, so `vmlab console` shows the lock screen. A second `app run` against the same machine and account takes the session over: both apps' windows move to the newest FreeRDP and the first command returns. On a Server with that policy turned off, each `app run` gets its own session. The first shared app on a machine waits about 40 seconds for TermService's listener, printing `[<machine>] waiting for Remote Desktop to listen on 127.0.0.1:3389`.

For X11 the CLI mints a cookie that the agent writes into a private Xauthority (display `:10` up); the CLI checks it on every connection and swaps in the host display's real cookie. A connected X11 program has the reach of `ssh -X` into the host X server, including reading other X clients' input.

The command stays in the foreground: a waypipe or X11 session ends when the program exits, an RDP session when FreeRDP exits. Ctrl-C closes a waypipe or X11 session and kills the guest program; on RDP it disconnects the Windows session, the program keeps running, and its windows return with the account's next shared app on that machine; close the program's own windows to end it. `--detach` makes the same protocol choice, re-runs itself as a background helper, prints ``sharing `<cmd>` from <machine> in the background (it ends when the program does)`` and returns; the helper has no terminal, so a daemon refusal is lost. Re-run without `--detach` to see one.

```sh
vmlab app run nix01 -- foot
vmlab exec --user root dev01 -- apk add waypipe foot
vmlab app run --detach dev01 -- foot
vmlab app run --via x11 nix01 -- xterm
vmlab app run --user admin win01 -- notepad.exe
vmlab app run --cwd 'C:\Users\dev' win01 -- notepad.exe notes.txt
```

Refusals (troubleshooting.md has causes and fixes):

| Message | When |
| --- | --- |
| `no graphical session: neither WAYLAND_DISPLAY nor DISPLAY is set` | No desktop session in the command's environment. |
| `nothing to run — usage: vmlab app run [lab/]machine -- <cmd> [args...]` | Nothing after `--`. |
| ``` `--via {mode}` shares apps from {family} guests; `{machine}` is a {other family} guest ``` | `--via` the guest family cannot serve. |
| ``` `--via waypipe` needs a Wayland session: WAYLAND_DISPLAY is not set ``` | `--via waypipe` on X11. |
| ``` `--via x11` needs an X server: DISPLAY is not set ``` | `--via x11` with no `DISPLAY`. |
| ``` this host has no `waypipe` on PATH (or `waypipe` in config.wcl), and DISPLAY is not set, so there is no X11 to fall back to ``` | Wayland host, no host waypipe, no Xwayland. |
| ``` no FreeRDP 3 on this host: shared apps from a Windows guest need `xfreerdp3` or `xfreerdp` on PATH, or `freerdp` in config.wcl ``` | Windows guest, no FreeRDP. |
| ``` `{machine}` has no `waypipe` on PATH for `{login}` ``` | Guest has no waypipe and the host has no `DISPLAY`. |
| ``` the agent on `{machine}` predates shared apps over `{mode}`; run `vmlab machine repair-agent {machine}` ``` | Old agent, or the legacy agent tier. |
| ``` RDP needs an account: declare a `login {}` on `{machine}` or pass --user/--password ``` | Windows with no login, or `--user SYSTEM`. |
| ``` {machine}: Windows `{edition}` has no Remote Desktop host; shared apps need Pro, Enterprise, Education or Server ``` | Windows Home. |
| ``` FreeRDP's `/app` option cannot carry `{value}` intact: its comma, quote and backslash rules would change it ``` | A Windows argument FreeRDP would alter. |

Exit status is the guest program's code (waypipe, X11) or FreeRDP's (RDP); Ctrl-C exits 130 and SIGTERM 143. Exit 2 (`invalid_argument`) is an RDP session with no account. Exit 6 (`unsupported`) is a guest with no waypipe or an agent that predates shared apps. Exit 1 (`failed`) covers the CLI's own refusals, a machine that is not running, a login that cannot be minted, Windows Home, and a host client that exits mid-session.

What shared apps do not do: vmlab turns on no audio, USB or printer redirection, although the protocols can carry some of them; it writes no host launcher entries (`.desktop` files) for guest programs; macOS guests are refused by name, and macOS hosts are not supported.

## vmlab console

Attaches a VNC viewer to a VM's display. Every VM serves VNC on a unix socket in the lab's runtime directory, and this command either launches a viewer against that socket or bridges the socket to a localhost TCP port and prints the address. It is the interactive counterpart of the screen verbs in snapshots-vision.md.

```sh
vmlab console [OPTIONS] <VM>
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The VM, as `[lab/]name`. A bare name is looked up in the lab of the current directory. |
| `--tcp` | Forward the VNC display over TCP instead of launching a viewer. |
| `-h`, `--help` | Print help. |

The command requires the lab daemon to be running already and never starts one: a stopped lab is refused with `lab "<name>" is not running`. It then checks the VM's `vnc.sock` exists and refuses when it does not, which is what a VM that has not been started looks like. Containers have no display, so this verb is for VMs only.

The viewer comes from the `viewer` command template in the host configuration (host-profiles.md) when one is set. Otherwise the command looks on `PATH` for `remote-viewer`, then `gvncviewer`, then `vncviewer`. A configured viewer is handed the socket path directly. A detected viewer needs TCP, so the command spawns a detached helper that holds a unix-to-TCP bridge open, launches the viewer against it, and prints `opened <lab>/<vm> in a viewer (closes with the window)`. The terminal is free straight away, and the bridge ends when the viewer window closes.

With `--tcp`, or when no viewer is found, the command binds a localhost port itself, preferring a VNC display port from 5900 upward so a client that takes `host:display` works, and prints `VNC for <lab>/<vm> on 127.0.0.1:<port>`. It then holds the bridge until Ctrl-C. This is the path to use under WSL 2, where the viewer lives on the Windows side and connects to the forwarded port.

```sh
vmlab console winsrv
vmlab console --tcp mixed-lab/winsrv
```

Exit status is 0 on success. The command sends no request that can fail after the liveness check, so every failure, including a lab that is not running or a missing socket, exits 1.

## vmlab cp

Copies a file or a tree between the host and a guest over the vmlab agent's file session, with no guest network and no share involved. Either side may be a guest reference spelled `<vm>:<path>`; the other is a host path. Parent directories on the receiving side are created.

```sh
vmlab cp <SRC> <DEST>
```

| Option | Meaning |
| --- | --- |
| `<SRC>` | Source: a host path, or `<vm>:<path>` to pull from the guest. |
| `<DEST>` | Destination: `<vm>:<path>` to push, or a host path when pulling. |
| `-h`, `--help` | Print help. |

The guest side is recognised by splitting on the first colon, so a Windows path keeps its drive letter: `box:C:/weave` is the machine `box` and the guest path `C:/weave`. The `<vm>` part accepts the `[lab/]name` form. When neither side is a guest reference the command is refused locally. A push whose host source does not exist is refused before any request is sent.

A push sends one file, or walks a directory and sends every file under it to the matching path below the guest destination, one request per file, keeping each file's mode. The daemon opens the host file itself, so the path is made absolute first, and verifies the digest end to end. It prints `pushed <bytes> bytes to <vm>:<path>` for a file and `pushed <n> file(s), <bytes> bytes to <vm>:<path>` for a tree.

A transfer never hangs silently. Every request on the file session runs under a progress watchdog: when nothing at all has arrived from the guest for 60 seconds while a request is outstanding, the copy fails with `the guest's agent answered nothing for 60s: <request> is unanswered and nothing else moved on the file channel`, prefixed with the file it was copying. The budget is silence, not elapsed time, so a slow transfer that is still moving never trips it. A guest whose agent noticed its own port connection reset fails the copy sooner, with `channel lost: port connection reset (…)`. Either way the failure is one file; rerun the copy.

A pull copies one guest file to the host path. When the host destination is an existing directory the guest file's name is kept under it. It prints `pulled <bytes> bytes to <path>`.

Note — transfers run as the agent identity: `cp` still runs as SYSTEM or root even on a machine that declares a `login {}`, unlike `exec` and `shell`. A pushed file is owned by the agent identity, not by the login `exec` and `shell` run as. To write into a login's home as that login, use the `as_login` handle in a provision script (logins.md).

```sh
vmlab cp ./tools/ dc01:C:/tools
vmlab cp dc01:C:/Windows/debug/netsetup.log ./logs/
vmlab cp mixed-lab/nix01:/etc/nixos/configuration.nix ./configuration.nix
```

Exit status is 0 on success. `not_found` (4) means the lab declares no machine by that name. `failed` (1) covers a machine that is not running, an agent that does not answer, a guest path that cannot be opened, and a digest mismatch. A malformed pair of arguments or a missing host source exits 1 before any request is sent.

## vmlab clipboard

Reads or writes a guest's clipboard over the guest agent channel. No guest network is involved, so it works on a machine with no NIC at all.

```sh
vmlab clipboard <COMMAND>
```

| Subcommand | Meaning |
| --- | --- |
| `get` | Write the guest clipboard to stdout, with no trailing newline added. |
| `set` | Set the guest clipboard from TEXT, or from stdin when TEXT is omitted. |
| `-h`, `--help` | Print help. |

The machine must be running with an agent that advertises the `clipboard` feature; see `vmlab machine capabilities`. The agent advertises it only where it can reach a display server, so on a headless guest both subcommands refuse with `the guest agent has no clipboard` and exit 6 (`unsupported`).

A Windows agent always advertises `clipboard`, but the Windows clipboard belongs to an interactive session. A locked session still counts as logged on, so the clipboard keeps working after the screen locks. On a guest at the lock screen with nobody logged on, both subcommands refuse at once with `<machine>: no one is logged on to the desktop; the Windows clipboard belongs to an interactive session (it works once a user logs on)` and exit 1 (`failed`). Log on at the console (`vmlab console`) and retry. Clipboard access does not need anyone at the desktop on Linux, where it depends only on the agent reaching a display server.

### vmlab clipboard get

```sh
vmlab clipboard get [OPTIONS] <MACHINE>
```

| Option | Meaning |
| --- | --- |
| `<MACHINE>` | The machine, as `[lab/]name`. |
| `--json` | Emit the raw JSON string instead of the bare text. |
| `-h`, `--help` | Print help. |

The guest's clipboard text is written to stdout byte for byte. No newline is appended, so what you pipe on is exactly what the guest held. With `--json` the text is printed as one JSON string literal instead. The agent is given 10 seconds to answer.

### vmlab clipboard set

```sh
vmlab clipboard set [OPTIONS] <MACHINE> [TEXT]
```

| Option | Meaning |
| --- | --- |
| `<MACHINE>` | The machine, as `[lab/]name`. |
| `[TEXT]` | The text to copy. Omit it to read stdin. |
| `--json` | Emit the raw JSON reply instead of a confirmation. |
| `-h`, `--help` | Print help. |

With a `TEXT` argument that text becomes the guest's clipboard. Without one, stdin is read to end of file and passed through verbatim, trailing newline included, so `vmlab clipboard get a | vmlab clipboard set b` round-trips exactly. Use `echo -n` when you do not want the newline `echo` adds. On success the verb prints `copied N bytes to "<machine>" clipboard`; with `--json` it prints the daemon's reply, which is `true`. The confirmation is printed only after the agent reports that the text is on the guest clipboard. An agent that predates the `clipboard_reply` feature sends no such report, so against one the confirmation means only that the request was sent. The agent is given 10 seconds to report.

### Examples

Move a password from one guest to another without typing it:

```sh
vmlab clipboard get dc01 | vmlab clipboard set client01
```

Paste a host file's content into a guest:

```sh
vmlab clipboard set client01 < notes.txt
```

Read a guest's clipboard into a shell variable:

```sh
token=$(vmlab clipboard get buildbox)
```

### Exit status

0 when the clipboard was read or written. Exit 4 (`not_found`) means the lab declares no machine by that name. Exit 6 (`unsupported`) means the agent lacks the `clipboard` feature. A machine that is not running, an agent that is not answering, a guest the agent cannot reach the clipboard of (nobody logged on to a Windows desktop), and a request that times out all exit 1 (`failed`). A qualified reference to a lab that is not running exits 1. A usage error exits 2.

## vmlab usb

Passes USB devices plugged into the host through to running VMs (PRD §5.2.1). The device leaves the host while a VM holds it.

```sh
vmlab usb list [--json]
vmlab usb attach [--force] [--json] <VM> <SELECTOR>
vmlab usb detach [--json] <VM> (<SELECTOR> | --all)
```

**Selectors**: `<vid>:<pid>` (`046d:c547`), `<vid>:<pid>@<serial>`, or `port:<bus>-<port>[.<port>...]` (`port:1-2.1.4`, always exactly one device). Matching nothing is refused; matching several is refused with every candidate listed by its `port:` selector.

### vmlab usb list

One row per host device, hubs hidden, in port order: `PORT`, `ID`, `SERIAL`, `SPEED` (`low`/`full`/`high`/`super`/`super+`), `ATTACHED TO` (`lab/vm` or `-`), `DEVICE`. Holders come from the supervisor's `usb.list`, which asks every running lab daemon (`machine.usb_attached`). With no supervisor running there are no labs, so sysfs alone is printed and no supervisor is started. `--json` is an array of the device records plus `attached_to`.

### vmlab usb attach

The VM must be running and have started with `usb = true` (vm.md). Refused, in order, when: the machine is a container (`"web" is a container — USB passthrough is for VMs`); the VM is not running, or has no controller (`"plain" has no USB controller to attach to — set `usb = true` on plain and restart it`); the selector is malformed, unknown or ambiguous; another VM in any lab holds the device (named `lab/vm`); the device has a HID boot keyboard or mouse interface and `--force` was not given (a wireless receiver often carries both interfaces and is named a keyboard; never force the host's only keyboard, since nothing is left to type the detach with); the vmlab process cannot open `/dev/bus/usb/BBB/DDD` read-write (the message gives `sudo setfacl -m u:<user>:rw <node>` and a udev rule — troubleshooting.md). On success: `attached 046d:c547 Logitech USB Receiver at port 1-2.1.4.1.4 to usbtest/u1`, and a `usb.attached` event.

The attach is QMP `device_add usb-host` on the VM's xHCI — `usbx.0` on q35/pc; on `virt` (aarch64, riscv64), which already has an xHCI, nothing is added and the existing controller is the one devices attach to — pinned by `hostbus`, `hostport` and `hostaddr` (device number), qdev id `usbhost-<port>`. Unplugging the device from the host drops it from the VM within ~2 s (`usb.detached`, `reason = "unplugged"`); replugging returns it to the host, never to the VM. An attachment is pinned to one plug-in of the device: a different device plugged into the same socket is never handed to the guest.

### vmlab usb detach

Matches the selector against what the VM holds (not the host), or takes everything with `--all`; waits for QEMU's `DEVICE_DELETED`. Prints `detached … from lab/vm` per device. A VM stop releases everything too (no per-device event). Attachments are never persisted. Online snapshots are refused while any device is attached; an online restore detaches them first (`reason = "restore"`).

### Exit status

0 on success. Exit 4 (`not_found`) for an unknown machine. Every refusal exits 1 (`failed`). A usage error (`detach` with neither a selector nor `--all`) exits 2.

## vmlab port

Prints the host port a running machine's forward to a guest port is bound on, and nothing else, for scripts (PRD §21.7). Works for any lab, frozen or not; read-only, it never starts a lab daemon.

```sh
vmlab port [--json] <[lab/]machine> <guest-port>[/tcp|/udp]
```

The lab comes from the working directory (with `--instance`/`VMLAB_INSTANCE`) or a `lab/machine` reference. It reads the lab's status and matches the machine's installed forwards (segment `forward {}`, container `port {}`, runtime `seg.forward`) on guest port (1 to 65535), and on protocol when a suffix is given (case-insensitive; `both` matches either). Several matches bound on one host port are one answer: the first, in the order `vmlab status` lists them. When matches sit on different host ports and a `/tcp` or `/udp` suffix would not settle it, the error lists every candidate. A directory with no lab file, given no `lab/machine` reference, fails as other verbs do, with exit 1. Plain output is the port and a newline; `--json` prints the forward's entry from `status --json` (`machine`, `segment`, `host_port`, `guest`, `guest_port`, `proto`, `auto`, and `declared_port` when shifted). Typical use: `curl "http://127.0.0.1:$(vmlab port web 80)/"`.

### Exit status

| Case | Exit | Message |
| --- | --- | --- |
| Malformed port or protocol | 2 (`invalid_argument`) | `` `80/sctp`: the protocol is `tcp` or `udp`, not `sctp` ``; a bad port says a guest port runs from 1 to 65535 |
| tcp and udp forwards on different host ports, no suffix | 2 | `"web" has more than one forward to guest port 80: 80/tcp on host port 18580, 80/udp on host port 58525; name one as 80/tcp or 80/udp` |
| No matching forward | 4 (`not_found`) | `"web" in lab "portcheck" has no forward to guest port 81; its forwards: …` (or `it has no forwards installed`) |
| Unknown machine | 4 | `no vm or container "nope" in lab "portcheck"` |
| Machine stopped (even if its forwards are still listed) | 5 (`conflict`) | `"web" in lab "portcheck" is not running` |
| Lab daemon not running | 5 | `lab "portcheck" is not running` |

## vmlab record

Records a VM's console to an MP4 or WebM file (PRD §11.1). The lab daemon owns the recording: it carries on after the command returns, survives guest reboots, `vm restart` and snapshot restores (the last frame is held across the gap and the recorder reconnects to the new QEMU), and is finalised to a playable file on `record stop`, `--max-duration`, `vm stop`, `down`, `destroy`, `vm destroy`, lab daemon exit and the `host.disk_low` watchdog. The recorder reads the VM's VNC socket, so it needs nothing in the guest and works before an agent exists. One recording per machine. Containers have no display and cannot be recorded. A VM with `audio = true` is recorded with its sound, never with the microphone. No captions, no GIF (convert the MP4 afterwards). Template build VMs cannot be recorded. The rules for what the video shows (pointer, ripple, idle compression, timeline) are in snapshots-vision.md under "Recording".

```sh
vmlab record start [-o PATH] [--fps N] [--size WxH] [--compress-idle[=SECS]] [--timeline] [--max-duration D] [--no-audio] [--json] <VM>
vmlab record stop [--json] <VM>
vmlab record status [--json] [VM]
```

`<VM>` is `[lab/]vm`. The CLI refuses a bad extension (anything but `.mp4`/`.webm`, `.gif` included) and a malformed `--max-duration` before contacting a daemon; a relative `-o` resolves against the shell's cwd and is sent absolute.

### vmlab record start

| Option | Meaning |
| --- | --- |
| `-o`, `--output <PATH>` | Output file; `.mp4` is H.264 (`yuv420p`), `.webm` is VP9. Default `.vmlab/recordings/<vm>-<UTC timestamp>.mp4` in the lab. |
| `--fps <N>` | Frames per second, 1 to 120. Default 30. |
| `--size <WxH>` | Output frame size; every frame is scaled with aspect kept and letterboxed into it. Both dimensions even, 16 to 7680x4320. Default `1920x1080`. |
| `--compress-idle[=SECS]` | Cut idle stretches longer than `SECS` (default 2) to their last 0.5 s, picture and sound. A stretch in which the guest plays sound is not idle. `=` required when a figure is given. |
| `--timeline` | Write `<output>.events.json` beside the video. |
| `--max-duration <D>` | Finalise after this much video: `90`, `90s`, `5m`, `1h30m`. |
| `--no-audio` | Leave out the sound of a VM with `audio = true`, which the recording has otherwise. |
| `--json` | Print the daemon's reply as JSON. |

The daemon checks, in order: the machine has a display (`unsupported`, `machine X has no display`); it is not already recording (`conflict`, naming the live file and `vmlab record stop X`); path absolute, size and rate acceptable (`invalid_argument`); an `ffmpeg` with the format's encoder exists (`failed`: `recording needs ffmpeg: none found on PATH, and the host config (config.wcl) names none under `ffmpeg``, or ``recording a .mp4 needs the `libx264` encoder, which <ffmpeg> -encoders does not list; install an ffmpeg built with it, or point the host config's `ffmpeg` key at one``; `.webm` needs `libvpx-vp9`). ffmpeg is the host config `ffmpeg` key (host-profiles.md) else `ffmpeg` on `PATH`, looked for only when a recording starts, never at `up` without `--record`. On success: `recording <lab>/<vm> to <path> (30 fps, 1920x1080[, compress-idle 2s][, timeline][, max 5m00s])` and a `record.started` event.

### vmlab record stop

Closes ffmpeg's input, waits for the trailer, prints `stopped recording <lab>/<vm>: <path> (1m35s of video)`, then `timeline: <path>.events.json` when one was written, and `it had already ended: <why>` when the recording finished on its own first. A machine not recording is `not_found` (`machine X is not recording`). Emits `record.stopped`.

### vmlab record status

One row per live recording: `MACHINE`, `ELAPSED` (wall clock), `STARTED` (UTC), `PATH`, `(OPTIONS)`; `no recordings` when none. A recording that ended on its own is finalised here and dropped from the list. `vmlab status` shows the same entries in a `RECORDING` section (machine, elapsed, path) whenever any is live, `-v` adds `recording=<path>` to the machine's detail line, and `--json` carries a per-machine `recording` object `{machine, path, started_at, elapsed_secs, options}`.

### --record on script, up, vm start, vm restart

`--record <vm>=<path>` (repeatable, one VM each; a VM named twice is refused) plus the same option flags, which apply to every recording named. The path is required, its extension picks the format as for `-o` (`.mp4` or `.webm`), and a relative path resolves against the shell's working directory. On `up`, `vm start`, `vm restart`: every `--record` is checked before anything boots and one refusal arms none; QEMU starts paused, the recorder attaches, the VM continues, so the video starts at the firmware's first frame; the recordings outlive the verb, which prints `recording <vm> to <path>`; a `--record` for a VM already running records it from now. On `script`: the recordings are checked before the script runs, so a VM with no display or a host with no `ffmpeg` fails the command before the script runs; recordings last exactly the run, started before the script and finalised when it returns, success or failure; the verb prints `recorded <vm> to <path>`.

### Exit status

0 on success. 4 (`not_found`): unknown machine, or `stop` on a machine not recording. 5 (`conflict`): already recording. 6 (`unsupported`): no display (every container). 2 (`invalid_argument`): the daemon refused the path, size or rate. 1 (`failed`): no ffmpeg or encoder, a `--record` VM that did not start, or ffmpeg failing at finalise. A bad extension or `--max-duration` is refused by the CLI with no code.

## vmlab snapshot

Takes, restores, lists and deletes snapshots of one machine or of the whole lab. A VM and a container snapshot identically. A snapshot records the machine's power state at capture: an online snapshot of a running machine carries disk, RAM and device state, and restoring it resumes the machine where it was; an offline snapshot carries disk state only and restoring it leaves the machine powered off.

```sh
vmlab snapshot <COMMAND>
```

| Subcommand | Meaning |
| --- | --- |
| `create` | Take a snapshot of one VM/container, or lab-wide with no `--vm`. |
| `restore` | Restore a snapshot (resumes running iff it was taken online). |
| `list` | List a VM's/container's snapshots. |
| `delete` | Delete a VM/container snapshot. |
| `-h`, `--help` | Print help. |

A bare name, or no machine at all, is resolved against the lab in the current directory, and the lab daemon is started if none is running.

Warning — snapshots are not a workspace backup: a dev machine's source lives on the host, which is what survives `destroy` and what a restore re-converges the guest from. Both `create` and `restore` print this sentence in their help and after a success that touched a dev machine with a workspace, and their refusals are built on it.

### vmlab snapshot create

```sh
vmlab snapshot create [OPTIONS] <NAME>
```

| Option | Meaning |
| --- | --- |
| `<NAME>` | Snapshot name. |
| `--vm <VM>` | Machine (`[lab/]name`); omitted = every VM and container in the lab. |
| `-h`, `--help` | Print help. |

Takes a snapshot named `NAME` of one machine, or, with no `--vm`, of every VM and container in the lab under the one name. A lab-wide snapshot is taken machine by machine; consistency across machines is best effort, not coordinated. Each snapshot is recorded in the lab's state with whether it was online and when it was taken, and for a container with the image digest it was taken against. Prints `snapshot "<name>" created`, followed by the workspace-backup warning when a snapshotted machine has a workspace.

For a dev machine with a workspace, capture is bracketed by the workspace syncer (dev-machines.md). A sync pass is flushed first, so the snapshot is coherent with the canonical copy. If the guest holds work the host has never seen, because the syncer is halted, has not completed a pass, or could not finish the flush, the capture **refuses**, naming the machine and the outstanding paths. There is no escape flag: a snapshot of a tree that exists nowhere else is not a thing to take against a warning. `vmlab dev sync flush` waits for a pending pass; a halt has to be resolved first with `vmlab dev sync resolve`. Every other machine passes straight through.

In a worktree lab family (worktrees.md), the capture refuses two names and asks for another: a locked snapshot's name, because its record says where that snapshot really lives, and the freeze point's name, because every lab of the family restores it.

### vmlab snapshot restore

```sh
vmlab snapshot restore [OPTIONS] <NAME>
```

| Option | Meaning |
| --- | --- |
| `<NAME>` | Snapshot name. |
| `--vm <VM>` | Machine (`[lab/]name`); omitted = every VM and container in the lab. |
| `--discard-guest-changes` | Restore a machine whose workspace is halted, throwing the guest copy of every conflicting path away. |
| `-h`, `--help` | Print help. |

Rolls one machine, or every machine in the lab, back to the snapshot `NAME`. A machine with no snapshot by that name fails with `"<machine>" has no snapshot "<name>"`; in the lab-wide form the first such machine stops the whole restore. An online snapshot resumes running; an offline one leaves the machine stopped. A container's snapshot is pinned to the image digest it was taken against, and restoring it against a different pinned image is refused, naming both digests, with the remedies of destroying the machine or restoring the original pin. Prints `snapshot "<name>" restored`, followed by the workspace-backup warning when a restored machine has a workspace.

For a dev machine with a workspace, restore is bracketed too. A restore rewinds the guest by hundreds of files at once, which a bidirectional syncer cannot tell from the developer having edited them and would carry onto the canonical copy. So the syncer is taken off the workspace before the rewind, a note that a **re-seed** is owed is written to the sync ledger, and after the rewind the syncer goes back on and runs the re-seed: a host-only reconcile that carries the canonical tree back into the guest and emits no guest-to-host action at all, completing before the watch reopens. The note rides the ledger, so a daemon that dies mid-restore still owes it, and a restore that fails after the note is written still runs it, with the reason on the event feed.

A workspace that is **halted** at restore time is refused by default, because restoring would silently destroy the guest copy of every conflicting path. The refusal names the affected paths and this verb's one escape flag, `--discard-guest-changes`, which restores anyway and throws those guest copies away. `vmlab dev sync diff` shows the guest copy host-side before you decide.

After an online restore, each machine whose `clock` is `host` (the default) has its clock set to the host's time through the agent, and the restore waits up to 60 s for the agent. When that fails the machine is still restored, and stderr gets `WARNING: "<machine>": the guest clock was not set to the host's time, so it resumes at the time the snapshot was taken: <reason>`. The reason is one of: no agent answered; the agent predates the `set_time` feature (`vmlab machine repair-agent` replaces it); the guest refused. An offline restore does not set the clock.

#### Restoring under a freeze

Once the main checkout's lab is frozen for worktree labs (worktrees.md), two kinds of snapshot restore differently, in the main lab and in every worktree lab built on it:

- The **freeze point**, the snapshot `vmlab worktree freeze` was given, is the state of the frozen files under the machine's disks. Restoring it stops a running machine, then replaces each disk with an empty overlay on its frozen file and writes no frozen file. Offline snapshots taken since the freeze are carried into the new overlay and survive; with none the restore is instant, and each one carried adds time in proportion to what it holds. An online one cannot be carried, so the restore refuses, naming it, until it is deleted. A disk that is not an overlay on the frozen file, such as one built from its template, refuses too.
- A **locked** snapshot, one the main lab took before the freeze, lives inside a frozen file that worktree labs read. Restoring it would write that file, so the restore refuses, naming `vmlab worktree thaw`.

Snapshots taken after the freeze restore as any other.

### vmlab snapshot list

```sh
vmlab snapshot list <VM>
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The machine, as `[lab/]name`. |
| `-h`, `--help` | Print help. |

Prints one row per snapshot of the machine: `NAME`, `KIND` (`online` or `offline`), `FREEZE` and `TAKEN`, the capture time in UTC. `FREEZE` is `-` for an ordinary snapshot, `freeze point (gen <n>)` for the snapshot generation `n` of a worktree lab freeze was taken at, and `locked (gen <n>)` for one taken before generation `n` was frozen; when any is locked, a last line says `vmlab worktree thaw` unlocks them. A machine with none, including a name the lab does not declare, prints `no snapshots for <name>`.

### vmlab snapshot delete

```sh
vmlab snapshot delete <VM> <NAME>
```

| Option | Meaning |
| --- | --- |
| `<VM>` | The machine, as `[lab/]name`. |
| `<NAME>` | Snapshot name. |
| `-h`, `--help` | Print help. |

Removes the snapshot from the machine's disk and from the lab's record. Prints `snapshot "<name>" deleted`. A locked snapshot is refused, naming `vmlab worktree thaw`. Deleting the freeze point removes it from this lab only: the frozen files and the other labs of the family keep it, and this lab can no longer reset to it.

### Examples

Checkpoint a domain controller before a risky change:

```sh
vmlab snapshot create --vm dc01 pre-upgrade
vmlab snapshot list dc01
```

```sh
NAME                     KIND     FREEZE                 TAKEN
pre-upgrade              online   -                      2026-09-02T09:14:31Z
```

Roll the whole lab back to a known state:

```sh
vmlab snapshot restore clean
```

Reset a worktree lab to the state the main lab was frozen in:

```sh
vmlab snapshot restore provisioned
```

Restore a dev machine whose workspace is halted, giving up the guest's copies:

```sh
vmlab snapshot restore --vm dev01 --discard-guest-changes before-refactor
```

### Exit status

0 on success, and 0 for `list` on a machine with no snapshots. Every refusal and failure not listed under exit 5 exits 1 (`failed`): an unknown machine, a missing snapshot, a capture refused because the workspace is not in step, a restore refused on a halted workspace or a changed image pin, and a snapshot the machine cannot take or restore. Exit 5 (`conflict`) means the supervisor tracks a lab with this name from another directory, or a freeze refused the verb: a locked snapshot restored, deleted or taken again, the freeze point taken again, or a freeze-point restore blocked by an online snapshot or a disk that is not an overlay on the frozen file. A usage error exits 2.

## vmlab dev

Holds the verbs that mean nothing for a machine that is not `@dev`: reading and resolving the workspace syncer (dev-machines.md).

```sh
vmlab dev <COMMAND>
```

| Subcommand | Meaning |
| --- | --- |
| `sync` | The workspace syncer: what it is doing, and what to do about a halt. |
| `-h`, `--help` | Print help. |

Every verb here that takes an optional machine resolves it through one ladder: the argument, then `VMLAB_DEV_MACHINE`, then the lab's default `@dev` machine. A rung that names a machine which is not a dev machine in this lab is an error that says which rung and lists the candidates. When no rung names one and no machine is the default, the error lists the dev machines and the ways to pick one. A lab with no `@dev` machine at all says so.

Exit status is 0 on success. The selection ladder and the lab file are checked locally and fail with 1. Requests the verbs send carry the wire protocol's error codes: `not_found` (4) when the daemon does not know the machine, and `failed` (1) for everything the syncer refuses, since the workspace verbs answer every refusal as `failed` with the reason in the message.

### vmlab dev sync

```sh
vmlab dev sync <COMMAND>
```

| Subcommand | Meaning |
| --- | --- |
| `status` | What the syncer last decided: halted paths, warnings, and what it skipped by name. |
| `flush` | Run a sync pass now and wait for it, rather than for the next edit. |
| `diff` | Show the guest's copy of a path beside the host's. |
| `resolve` | Pick which side wins at a halted path, and carry it out. |
| `-h`, `--help` | Print help. |

Resolution is host-side, necessarily. The host opens channels and the guest answers, so there is no guest-to-host control path: a `vmlab` inside the dev machine could not call back. These verbs are typed in the lab directory on the host, not in a shell inside the guest. The guest's only signal of a halt is the marker file `.vmlab-sync-halt` at its workspace root, which lists the halted paths.

All four verbs talk to a lab daemon that is already running and never start one: a syncer exists only while its machine is up, so starting a daemon would boot a lab in order to answer no. A lab that is not running is refused with a pointer to `vmlab up`. A machine that is up but declares no `@dev(workspace = …)`, or is not up, is refused with `has no workspace syncer running`.

### vmlab dev sync status

```sh
vmlab dev sync status [MACHINE]
```

| Option | Meaning |
| --- | --- |
| `[MACHINE]` | Which dev machine. Default: `VMLAB_DEV_MACHINE`, then the lab's default `@dev` machine. |
| `-h`, `--help` | Print help. |

`status` reads the syncer's report off the lab status projection, the same value `vmlab status` reads, and prints it in the order it matters. First the halt, whole, when there is one: the headline names the machine and how many paths conflict, or the bulk-delete guard that tripped, then each halted path with its reason, a count of any not listed, and the routes out. Without a halt the first line says the workspace is in step with its pass count, or is a number of paths behind the canonical copy, or has not completed a pass yet.

Then everything the syncer declined to do or is waiting on, each by name: a `waiting` line while both directions wait on a stat-walk, a `re-seeding` line while the bracket after a snapshot restore runs, a `volume` warning naming a subtree that carried an unusual amount of work, a `trouble` line when the last pass could not finish, the count of watch discontinuities answered with a full walk, `.git` paths deferred while a lock is held, paths not yet carried across that a snapshot capture would refuse on, and paths not synced by name with their reasons, such as a socket or a file over the size guard.

```sh
$ vmlab dev sync status
the workspace on "dev01" has stopped, both directions, on 2 conflicting paths

  src/main.rs
      both sides changed it since they last agreed
  README.md
      both sides changed it since they last agreed

`vmlab dev sync diff <path>` shows the guest copy host-side; `vmlab dev sync resolve <path> --host` or `--guest` picks a side, and `--all` takes the batch. Making both sides identical by hand needs no verb at all — the next pass adopts them as agreed. Both copies are still where they were: a halt writes neither and deletes neither.
```

Exit status is 0 on success and 1 when the lab is not running or the machine has no syncer.

### vmlab dev sync flush

```sh
vmlab dev sync flush [MACHINE]
```

| Option | Meaning |
| --- | --- |
| `[MACHINE]` | Which dev machine, through the same ladder as `status`. |
| `-h`, `--help` | Print help. |

`flush` asks the syncer to run a pass now, waits for that pass to complete, and prints the same report `status` prints, so the effect of the flush is visible. It is the pass a snapshot capture runs first. The pass carries every write made on either side before the flush and left alone since, waiting out the 250 ms quiet period for a path still inside it. A file still being written stays pending and is listed as not yet carried. A halted workspace stays halted: a flush carries nothing across a halt. The wait gives up after 120 seconds and says to check `vmlab status` for whether the machine is still answering.

```sh
vmlab dev sync flush dev01
```

Exit status is 0 on success and `failed` (1) when the pass does not complete or the machine has no syncer.

### vmlab dev sync diff

```sh
vmlab dev sync diff [OPTIONS] [PATHS]...
```

| Option | Meaning |
| --- | --- |
| `[PATHS]...` | Workspace-relative paths. Default: every halted path. |
| `--machine <MACHINE>` | Which dev machine, through the same ladder as `status`. |
| `-h`, `--help` | Print help. |

`diff` brings the guest's copy of each path to the host and shows it beside the host's. The host copy is a directory on this workstation; only the guest's is behind the seam, which is why the verb exists rather than opening a shell and looking. With no path and no halt it is refused, because there is nothing to name.

The output opens with the host root and the guest root, then one section per path. Two identical copies say so, and that the next pass adopts them with no verb. A path one side lacks says which. Two readable text copies print as a unified diff, `-` for host lines and `+` for guest lines, up to 2000 lines a side; past that, or for a binary or a file the guest would not send whole, each side prints its size and digest prefix and why it was not shown.

```sh
vmlab dev sync diff
vmlab dev sync diff src/main.rs --machine dev01
```

Exit status is 0 on success and `failed` (1) when no path is named and nothing is halted, or the guest copy cannot be read.

### vmlab dev sync resolve

```sh
vmlab dev sync resolve [OPTIONS] [PATHS]...
```

| Option | Meaning |
| --- | --- |
| `[PATHS]...` | Workspace-relative paths. Omit with `--all`. |
| `--host` | The canonical host copy wins: carry it into the guest. |
| `--guest` | The guest's working copy wins: carry it onto the canonical copy. |
| `--all` | Every halted path, as the halt currently stands. |
| `--machine <MACHINE>` | Which dev machine, through the same ladder as `status`. |
| `-h`, `--help` | Print help. |

`resolve` records which side wins at the named paths and runs a pass that carries it out, then prints the report. There is no default side: exactly one of `--host` and `--guest` is required, and the two conflict. Paths are required unless `--all` is given, which the daemon expands from the halt it is holding, so a thirty-thousand-file halt needs no list. `--all` on a workspace that is not halted is refused with `there is nothing to resolve`. Named paths are recorded as given, and the pass that follows carries the chosen side across at each of them.

Warning — the losing copy is overwritten and is not recoverable from vmlab. Run `vmlab dev sync diff` first. Making both sides identical by hand is a third route that needs no verb: the next pass adopts them as agreed.

```sh
vmlab dev sync resolve src/main.rs --guest
vmlab dev sync resolve --all --host
```

Exit status is 0 on success, 1 when no side or no path is given, and `failed` (1) when the workspace is not halted or the pass does not complete.
