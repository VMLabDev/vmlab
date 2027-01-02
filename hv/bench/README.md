# vmlab-hv benchmarks (D2, D28)

The continuous benchmark suite that holds the phase gates: on TCG arches
(aarch64, riscv64) `vmlab-hv` with `accel: tcg` must reach at least 100 %
of QEMU TCG's speed on this host (D1, `notes/04-speed-bar.md`); on x86_64
KVM it must hold HV-D28 before the VM default flips (`notes/29-performance.md`):
boot to agent ready no slower than QEMU, virtio-blk and virtio-net at
least 80 % of QEMU's throughput. Tracked by a result history and a
regression check (D2). TCG baseline method and first numbers:
`notes/03-architecture-baseline.md`; the phase-2 gate verdicts live in
`bench/PHASE2-GATE.md`.

## Recipes

| Recipe | Does |
|---|---|
| `just bench-run backend='qemu' arch='all' vcpus='1,4' repeats='3' guest='debian-13'` | run the TCG suite, append to the history |
| `just bench-run-kvm backend='qemu' guest='ubuntu-26.04' repeats='3'` | run the x86_64 KVM suite (guest `ubuntu-26.04` or `windows-10`; vcpus defaults to the template's) |
| `just bench-run-g2g backend='qemu'` | the x86_64 guest-to-guest net pair (two VMs at once) |
| `just bench-run qemu riscv64 1 3 flat-rv64gc` | run the flat-image QEMU TCG baseline for the two warm interpreter workloads |
| `just bench-run interpreter-block riscv64 1 3` | run the flat rv64gc images on the run loop of the new core (`vmlab-hv-tcg-rv64`, 3b card C5), CoreMark checked by its own checksums |
| `just bench-run interpreter aarch64 1 3` and `just bench-run qemu aarch64 1 3 flat-a64` | run the flat aarch64 images on the aarch64 interpreter and on QEMU TCG |
| `just bench-report` | print the per-workload trend, and hv-vs-qemu against the phase's bar |
| `just bench-check` | fail (exit 1) if the latest run of a backend regressed beyond measured noise |
| `just bench-test` | the suite's own unit tests |

`bench-run` flags map 1:1 to `python3 bench/run.py` flags:
`--cpus PIN` overrides the taskset window, `--timeout-scale N` widens every
ceiling for a slow backend, `--keep` preserves per-run scratch, `--dry-run`
prints the plan without booting anything.

`--qemu-cpu MODEL` (aarch64, or a riscv64 VM template, and `--backend qemu`
only) sets QEMU's `-cpu`,
with optional `,property=value` pairs, for example `cortex-a53` or
`max,pauth=off`. The defaults are `max` for a VM template (vmlab's argv) and
`cortex-a53` for `flat-a64`. A row records its model in `env.qemu_cpu` (a
flat row in `env.qemu.cpu`). `bench-check` and `bench-report` keep each model's rows
apart, and a vmlab-hv row takes its `qemu_baseline` from the default
model only. Rows of another model are measurements beside the baseline
(3e DESIGN.md P6).

### Focused phase-2 quiet window

`python3 bench/phase2_window.py` runs only sequential writes, UDP TX, and
guest-to-guest TCP in both directions. Each backend gets three fresh-overlay
repeats. The order alternates QEMU/HV, HV/QEMU, QEMU/HV for each suite.
Allow 6-8 minutes on helios. Builds and CI run outside this window.

Prepare the release binary, iPXE ROM, and existing C benchmark tools first.
`python3 bench/phase2_window.py --preflight` checks these assets and prints
their hashes without starting a VM. `--dry-run` prints the twelve-configuration
plan. `--hv-bin PATH` selects a previously built binary. Its resolved basename
must be `vmlab-hv` or `vmlab-hv-test-*` so host VM counting includes it.

The script reserves all four shared admission locks and refuses a running
project VM. Android is excluded. Every launch retains the 24 GiB, zero-swap
scope and host-wide count check. A one-second monitor checks VM ownership,
cgroup limits, and host load. Temporary VM directories are removed on success
or failure; logs and the JSON result remain under `bench/run/phase2-window-*`.
`--output PATH` selects a new result file and refuses an existing path.

Only a complete cohort appends history: eight records for G4, G7, G9, and
G10, with three samples each. UDP delivery below 90%, unequal TCP byte counts,
an unexpected VM exit, or a monitor failure aborts the cohort. The JSON retains
failed attempts and reports each backend's median and max-minus-min spread in
the workload's units. Exit 0 means measurement completed; strict numerical bar
verdicts remain explicit in the result. The script changes no default.

## Workloads

Per guest arch (aarch64, riscv64), per vCPU count (1 and 4), N repeats,
from the local vmlab templates (`/var/lib/vmlab/templates/<arch>/` and the private `~/.local/share/vmlab/templates/<arch>/`, or `VMLAB_BENCH_TEMPLATE_ROOT` alone;
newest version dir; a fresh qcow2 overlay per repeat — the template is never
written):

1. **boot_to_agent_ready** — process spawn to the guest agent answering its
   Hello on `vmlab.agent.0`, dialed fresh every second exactly like vmlab's
   readiness poller (an early persistent connection's Hello is never
   answered; notes/03 §1).
2. **sha256_256M** — `sha256sum` over 256 MiB written by `dd` from
   `/dev/zero`; timed host-side through the agent's `open_exec`. The input is
   fixed, so the digest is asserted identical across repeats.
3. **xz_9_32M** — `xz -9 -T1` over 32 MiB of repeated text, timed the same
   way.


Every repeat also verifies the xz roundtrip (`cmp`) and that the guest
really sees the configured CPU count (`nproc`).

## x86_64 KVM workloads (phase 2, HV-D28)

Per guest template (ubuntu-26.04, windows-10 — the template's own vCPU
count and memory), N repeats, fresh qcow2 overlay per repeat:

1. **boot_to_agent_ready** — process spawn to vmlab's own readiness: the
   agent's answered Hello plus, for the sysprep-generalized windows
   template, both setup phases cleared and the first-boot reboot done
   (the gate vmlab's provision script applies). Both current backends
   reboot in-process. The runner retains a respawn path for older
   vmlab-hv binaries that exit on reset. The clock starts at the first spawn.
   The OVMF pair comes from vmlab's installed guest bundle, or from the
   directory `VMLAB_BENCH_OVMF_DIR` names.
   During Windows readiness, control-socket reset events cancel commands on
   the previous agent session. The runner reconnects and repeats the same
   readiness probe instead of waiting for an exec timeout after a reboot.
   Windows marker, OOBE, reboot detection and post-reboot Hello probes
   target one-second intervals between starts. A slow guest command can
   extend an interval. Before each launch the runner times `fdatasync`
   on a fresh 4 KiB file in the overlay directory. This measures host
   storage latency at launch and runs outside the boot timer. The
   per-boot `result.json` records `host_sync_latency_ms`. History records
   `env.readiness_probe_interval_s` and lists the sync latencies in
   `env.repeat_host_sync_latency_ms` in the same order as `samples`.
2. **blk_seq_read_mbps** — 1-MiB O_DIRECT reads over the template-backed
   overlay's allocated extent (`/dev/vda`), via bench/randblke.c copied in
   through the agent (the template ships no fio, and GNU dd's
   `iflag=direct` buffer is refused with EINVAL by the virtio-blk device).
3. **blk_seq_write_mbps** — 512 MiB of 1-MiB O_DIRECT writes with a final
   `fdatasync` inside the timed window, to a fresh file on the overlay.
4. **blk_rand_read_4k_iops** / **blk_rand_write_4k_iops** — 4-KiB O_DIRECT
   ops at fixed-seed random offsets (reads over the allocated extent,
   writes over a preallocated 1-GiB file).
5. **net_tx_udp_mbps** — the guest blasts 65 000-byte UDP payloads at the
   host peer for 12 s; the rate is what the peer received: guest →
   virtio-net → the backend's stream netdev → vmlab's 4-byte-big-endian
   framing → the unix socket. Delivery below 90 % of what the guest sent
   fails the repeat instead of recording a broken number.
6. **net_rx_udp_mbps** — the peer blasts the guest for 12 s; the rate is
   the guest interface's own `rx_bytes` delta (kernel-counted, immune to
   userspace starvation under the flood).
7. **net_g2g_a2b_tcp_mbps** / **net_g2g_b2a_tcp_mbps** (`--suite g2g`) —
   two VMs on one two-port hub (raw byte pump, the framing is
   transparent), real TCP between the guest stacks, both directions,
   receiver-side bytes.
8. **idle_cpu_pct** — host CPU (utime+stime of the whole VM process, all
   threads) over a 60 s idle window, as a percentage of one core.
   Reported against QEMU; D28 sets no bar for it.

The original `full` and `g2g` suites carry the one forced
deviation: `host_mtu=65520` (jumbo frames keep the stdlib guest tools and
the framing peer off the measured ceiling). The windows-10 template runs
boot_to_agent_ready only.

### Default-MTU and multi-flow networking

The additional guest-to-guest suites use Linux guests at MTU 1500:

| Suite | TCP connections per direction | Workloads |
|---|---|---|
| `g2g1500` | 1 | `net_g2g1500_a2b_tcp_mbps`, `net_g2g1500_b2a_tcp_mbps` |
| `g2g-multiflow` | 4 concurrent | `net_g2g1500_multiflow_a2b_tcp_mbps`, `net_g2g1500_multiflow_b2a_tcp_mbps` |

The runner accepts `--suite g2g1500` or `--suite g2g-multiflow` with
`--arch x86_64 --guest ubuntu-26.04`. These suites use a 12-second send
window in each direction and count TCP payload bytes at the receiver.
The multi-flow sender establishes every connection before releasing a
shared send window. The receiver reports bytes per flow. A missing flow or
byte mismatch fails the repeat.

For these suites, vmlab-hv attaches both guests using `stream_vnet` with one
offered queue pair per vCPU. The two-port hub passes the versioned metadata
and large segments unchanged. QEMU retains its raw stream framing. The
environment records `nic_mtu`, `tcp_flows`, `nic_framing`, and `queue_pairs`.

The new workload names keep MTU-1500 samples separate from jumbo history.
They have no D28 bar and do not change the existing gates. The QEMU/HV
comparison runs in the release quiet window. Tool regression checks use
host loopback and do not run that comparison.

## Backends (x86_64)

- **qemu** — vmlab's exact argv for the profile shape
  (`src/qemu/cmdline.rs build_args`, mirrored black-box in `docs/hwref`):
  `q35`/`kvm`, `host,vmx=off,svm=off` (plus the Hyper-V enlightenments and
  the kvm-pit global for windows on this AVIC host), SeaBIOS or the OVMF
  pflash pair, virtio-serial `vmlab.agent.0`, one qcow2 overlay on
  virtio-blk (SeaBIOS bootindex), one stream-netdev virtio-net NIC,
  virtio-vga, `-usb` + usb-tablet, `-S` then QMP `cont`.
- **vmlab-hv** — the same machine as a machine description, every device
  at the PCI function QEMU auto-assigns for that argv (00:01.0 console,
  00:02.0 blk, 00:03.0 net, 00:04.0 vga, 00:05.0 the xHCI that replaces
  QEMU's ICH9 USB set, D6; AHCI at 00:1f.2 as on q35), launched `--paused`
  and released with a control-socket `resume`. The NIC carries the
  separately built iPXE ROM (D16) where QEMU loads its own combo ROM.

The host side of the segment is `bench/netpeer.c` (`netpeer peer`:
  ARP responder, byte counter, on-command blaster; `netpeer hub`:
  two-port pump), built on demand into `bench/run/bin/`.

## Noise control

The interpreter micro-benchmarks use flat RV64 images rather than booting a VM:

- **interpreter** selects indexed generated IR with guarded memoization.
- **interpreter-reference** selects named frames without memoization.
- **interpreter-specialized** selects warm shared scalar blocks. It excludes
  training time and records that time separately.

Run `just bench-run interpreter-specialized riscv64 1 3` for three pinned
samples of the 30-million-instruction scalar loop and 1,000 iterations of the
CRC-checked CoreMark algorithm mix. The longer mix reduces the timing noise and
fixed startup contribution of the earlier one-iteration workload; it has a
distinct history key. Reference and indexed backends retain one iteration.
These workloads do not establish Linux boot performance or an
official CoreMark score. Measurements include guest instruction counts,
execution and initialization time, native and training instructions, slow
continuations, and cache evictions. Backend selection clears inherited debug
and execution flags. Guest failures and CRC mismatches fail the run.

### QEMU TCG on the flat images

`just bench-run qemu riscv64 1 3 flat-rv64gc` records the `qemu` backend
for the same two warm workload keys the `interpreter-specialized` backend
owns. The interpreter binaries run unchanged: QEMU boots each ELF on the
minimal `spike` machine (`-bios none`, one `rv64` hart, TCG, no devices
the images touch), whose HTIF device honours the images' existing `tohost`
exit store — `bench/rv64/start.S` only grew the `fromhost` symbol and the
8-byte symbol sizes QEMU's discovery needs, symbol-table changes that leave
the executed stream and every instruction count identical (the run asserts
the loop's 3N+overhead count against the interpreter). The scalar loop
exists as an image too (`bench/rv64/loop.S`): the three encodings
`examples/micro.rs` writes in `loop` mode, behind a minimal `li x2` stub at
the common 0x80000000 entry. A one-iteration build measures QEMU's own
spawn-plus-teardown; its median is subtracted from every sample and both
numbers land in the record. MIPS uses the instruction count of the same
flat image measured once under the interpreter, so interpreter and QEMU
lines share workload keys, binaries, stop condition and unit, and
`bench-report` prints the D1 ratio directly. QEMU TCG translates as it
executes; its numbers cannot exclude a training phase the way the warm
interpreter numbers do, and the records say so (`warmup_excluded: false`).

### The aarch64 interpreter on flat images

`just bench-run interpreter aarch64 1 3` and
`just bench-run qemu aarch64 1 3 flat-a64` run the two flat aarch64 images of
`bench/a64` (`bench/micro_a64.py`): on the interpreter loop of
`vmlab-hv-tcg-aarch64` (its example `a64_bench`), and on QEMU TCG
(`-machine virt -cpu cortex-a53`, the image as an ELF at EL1). They hold the
gate of phase 3d, DESIGN.md M6: the interpreter runs the CoreMark mix at 100
MIPS or more.

- **scalar_loop_300000000**: `bench/a64/loop.S`, the loop of three
  instructions of `just tcg-a64-mips`, 100,000,000 times. The run asserts the
  count of 3 N + 14 instructions.
- **coremark_algorithms_1000**: the unchanged upstream `iterate()` and the
  three algorithms, 1,000 iterations on 2,000 bytes with the seeds of a
  performance run. The image leaves its three checksums in X2 to X4, and the
  run compares them with CoreMark's own values (`0xe714`, `0x1fd7`, `0x8e3a`).
  It is a checked instruction mix and not a reportable CoreMark score.

An image has no MMU, no device and no system register, uses no FP or vector
register (`-mgeneral-regs-only`) and only aligned accesses (`-mstrict-align`),
and is linked without relaxation, which would put a `nop` in it. It ends with
the semihosting call `SYS_EXIT` (`hlt #0xf000`). On the interpreter `HLT`
takes the Undefined Instruction exception, and `a64_bench` stops the run
there. QEMU ends with the exit code of the call,
so a wrong checksum fails the run on both sides.

A history line of these workloads holds seconds as `samples`, as every line
does, and the MIPS of each sample as `mips_samples` with `mips_median`. The
interpreter's time is inside the process and holds the translation of the
blocks. A QEMU sample is the wall time of the process less the median of
fifteen runs of the loop image with one iteration, and its MIPS divide the
instruction count of the interpreter on the same image by that time. QEMU is
the yardstick only: no product path starts it.

- **Pinning, TCG suites** (aarch64, riscv64): the VM process tree runs under
  `taskset -c` on whole physical cores, both SMT threads of each, so that the
  sibling of a VM thread is inside the pin and the bench puts nothing else
  there. The topology comes from `/sys/devices/system/cpu`
  (`thread_siblings_list`, the L3 of `cache/index3`), never from fixed CPU
  numbers. smp1 gets two cores, smp4 five (one per vCPU plus one). Before it
  pins, the bench samples `/proc/stat` for one second and takes cores whose
  every thread was at most 10 % busy: on one L3 if one L3 has enough, the
  group and the cores highest in the topology first; else free cores on any
  L3; else the free ones plus the least busy, and the row says `loaded`. On
  helios, an idle host gives smp1 cores 14 and 15, pin `14-15,30-31`.
  `--cpus` overrides the choice and is recorded as given.
  Affinity does not keep other host work off the reserved cores, so every
  row records what that work did (below).
- **Pinning, x86_64 suites**: a fixed window of logical CPUs in the top half
  of the topology (smp1 → e.g. `16-19`, smp4 → `16-23` on the 32-thread host
  this was written on; `--cpus` overrides).
  Every backend gets the same window. The g2g pair pins one VM per half
  (`16-19` + `20-23`) so they use disjoint logical CPUs.
  On helios, CPUs 16-23 are one SMT thread each on cores 0-7. Their siblings
  0-7 remain outside the window. Affinity does not reserve either thread
  against other host work.
- **UDP transmit (G7)**: the sender runs on the last guest CPU (CPU 1 in
  the two-vCPU window), and the host peer runs on the highest CPU in the
  runner's allowed CPU set (CPU 31 on helios with unrestricted affinity).
  The single-VM history records both CPU IDs. The peer's stderr is retained
  in `netpeer.stderr.log` for each run, including failed runs.
- **Recorded per run**: cpufreq governor, load average (start and end of
  each repeat), pin window, memory cap, template version, backend version,
  host CPU count, git commit (with dirty marker), and for x86_64 the APIC
  virtualisation fact, the NIC MTU and the block tool actually used.
  A TCG row also has `env.cores` and `env.repeat_host_load`, described in
  "Reading a row taken under load" below.
- **Repeats**: N per configuration (default 3); the history stores the
  samples, the median, and the max-min spread.
- **Safety**: at most two VMs at a time (only the g2g pair), always inside
  `systemd-run --user --scope -p MemoryMax=24G -p MemorySwapMax=0`, always
  reaped (group kill plus a run-path sweep) even on failure.

## History

One JSON line per (backend, arch, guest, vcpus, workload) per run, appended
to `bench/history/<arch>.jsonl`; the file is committed, so the trend
survives. Fields:

| Field | Meaning |
|---|---|
| `recorded` | ISO timestamp of the aggregated entry |
| `commit`, `dirty` | worktree commit the suite ran from |
| `host` | hostname |
| `backend` | `qemu` or `vmlab-hv` |
| `arch`, `guest`, `vcpus`, `workload`, `unit`, `direction` | the configuration; `direction` says which way is a regression (`lower` for seconds and CPU %, `higher` for rates) |
| `repeats`, `samples` | N and the raw values |
| `median`, `spread` | median and max-min of the samples |
| `qemu_baseline` | on `vmlab-hv` lines: the newest same-config QEMU record (median, spread, commit, recorded); `null` on `qemu` lines |
| `env` | the noise-control record above |

### Reading a row taken under load

A TCG row records the reserved cores in `env.cores`:

| Field | Meaning |
|---|---|
| `pin` | the `taskset -c` list the VM ran under |
| `cores` | the reserved physical cores, each the list of its SMT threads |
| `siblings_reserved` | every sibling of a pinned CPU is inside the pin; `false` only for a `--cpus` that splits a core |
| `chosen` | `free` (every thread of every core was idle), `loaded` (too few free cores, the least busy filled the rest) or `override` (`--cpus`) |
| `busy_at_choice` | each pinned CPU's busy fraction over the one-second sample before the choice |

and, one entry per repeat in sample order, `env.repeat_host_load`:

| Field | Meaning |
|---|---|
| `reserved_busy_cpus` | busy CPUs (sum of busy fractions from `/proc/stat`) on the pinned CPUs over the repeat: the VM and any other work that ran there |
| `other_busy_cpus`, `other_cpus` | busy CPUs on the rest of the host, and how many CPUs that is: other work only |
| `loadavg_start`, `loadavg_end` | `/proc/loadavg` around the repeat |

A row is comparable with another when both have `chosen: free`,
`siblings_reserved: true`, and a `reserved_busy_cpus` close to the VM's own
use. A one-vCPU TCG boot keeps about one CPU busy (0.92 for the Fedora 44
boot of 2026-11-28 on helios, 176.93 s, with 4.39 of 28 other CPUs busy), so
on a two-core reserve a value well above 1.2 says other work ran on the
reserved threads during that repeat. `other_busy_cpus` does
not touch the reserved cores, but a high value (a build on most of the
host) still slows them through shared L3 capacity, memory bandwidth and a
lower boost clock. Read such a repeat as an upper bound on the time, not as
a regression: compare it only with rows of similar `other_busy_cpus`, or
take it again on a quiet host. `bench-check` does not read these fields.

`bench-check` compares, per configuration, the latest entry with the
previous one **of the same backend**, and fails when the median moved by
more than the noise **in the workload's worse direction**: the larger of
the two spreads, or 5 % of the previous median. Cross-backend comparison
is the phase bar; `bench-report` prints the hv/qemu ratio against it
(TCG ≥ 1.00x, x86_64 boot ≤ 1.00x and throughput ≥ 0.80x) rather than
gating on it, because the bar gates flipping a default, not every commit.

## Windows readiness timing on helios (card #96)

Windows boot results include `windows_boot_milestones_s` in each run's
`result.json` and `env.repeat_windows_boot_milestones_s` in benchmark history,
in the same order as the boot samples. The milestones are elapsed monotonic
seconds from the initial launch. Subtract adjacent milestones to compare the
time to observe the specialize marker, wait for OOBE, settle AppX, and reboot.
An OOBE timeout, additional reboot requests, and a host restart have their own
milestones. The timestamps record host observations and include probe latency.
The total boot sample still ends at the final agent handshake.

A short diagnostic on helios on 2026-11-18 UTC used harness commit
`9e205fa9`, QEMU 11.1.3, Windows 10 template `19045.2006.10` (standard
variant), four vCPUs pinned to CPUs 16–23, and the performance governor.

| Repeat | Boot to ready (s) | Host fdatasync before launch (ms) |
|---|---:|---:|
| 1 | 141.32 | 5.135 |
| 2 | 125.73 | 6.394 |

The median was 133.53 s and the max-minus-min spread was 15.59 s (11.7%).
At this median, 2% is 2.67 s and the one-second probe interval is 0.75%.
At card #72's 94.96 s QEMU median, the interval is 1.05%, down from 5.27%
for the previous five-second sleep alone. This describes the polling
granularity for a single readiness phase. Guest command duration, several
separately polled phases, and run-to-run variation all affect the total.
The observed spread exceeds 2%. Another card's CI check overlapped the
diagnostic, and the planned vmlab-hv binary disappeared from its build cache
before that half of the run. A quiet-window comparison is still required
to establish whether the end-to-end measurement can distinguish a 2% change.
The raw record is at `/home/vmlab/src/stc/logs/card-96-windows/x86_64.jsonl`
on helios.

## Profiling hooks

The suite runs backends with the ambient environment, so the emulator's
switches (interpreter-only, block counts, JIT perf maps) reach the VM by
setting them before `bench-run`; each run directory under `bench/run/`
(gitignored) keeps `serial.log`, `stderr.log` and `result.json` with every
raw timing, and `--keep` also preserves the overlay and vars so a run can be
inspected post mortem.

The leaf-IP sampler is `bench/ipsample.c`, built with
`cc -O2 -o bench/run/bin/ipsample bench/ipsample.c` after the benchmark
tools directory exists. Its invocation is `bench/run/bin/ipsample PID SECONDS`.
It resolves runtime addresses through ELF load segments and symbol sizes;
`--self-test` checks its own symbol resolution. Sampling is requested at
1 kHz per existing thread with kernel and guest exclusion. Unresolved
instruction pointers remain visible. These histograms identify sampled
instructions, not call counts or wall-time percentages.
