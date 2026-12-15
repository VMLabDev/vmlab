# KSM on template clones, helios, 2026-12-15

With `ksm = true` (#2297) and the host scanner on, KSM merged 44 to 53% of the
guest RAM of 4 and 8 idle clones of one template. Under a light load it
merged 22 to 54%. The cost was 1 to 17% of one host CPU for `ksmd`. At the
kernel's default scan rate, 8 Linux clones and 4 or 8 Windows clones had no
page merged after 5 minutes. Recommendation: keep `ksm` off by default (see
the last section).

## Setup

- Host: helios, AMD Ryzen 9 9950X (32 threads, one NUMA node), 186 GiB RAM,
  kernel 7.3.1-1-cachyos. Release builds of `vmlab` and `vmlab-hv` from
  `7fe462f79` (`next` with #2297), driven through the CLI, with no NIC and
  no share on any machine.
- Linux: `x86_64/ubuntu-26.04` 26.04.3, 2 vCPUs, 2 GiB, q35 and SeaBIOS.
- Windows: `x86_64/windows-server-2025` 26100.1742.9, 2 vCPUs, 4 GiB, q35,
  OVMF and a TPM.
- One lab per OS declared clones `c1` to `c8` with `ksm = true`. `vmlab up
  --wait c1 c2 c3 c4` started the first 4. After their run, `c5` to `c8` were
  added to the running 4 for the 8-clone run. Every `vmlab-hv` had 2
  (Linux) or 3 (Windows) mappings with the `mg` flag in `smaps`. No machine
  printed the KSM warning.
- KSM start values: `run=0`, `pages_to_scan=100`, `sleep_millisecs=20`,
  `merge_across_nodes=1`, `use_zero_pages=0`. Only `run` and `pages_to_scan`
  were changed. The script set both back to the start values on exit
  (19:11 and 20:22), and the file values were checked after each run.
- A sample every 15 s: `/sys/kernel/mm/ksm/*`, the `utime+stime` of `ksmd`,
  `VmRSS`, CPU time and `ksm_merging_pages` of each `vmlab-hv`,
  `/proc/meminfo` and the load average. The samples are in
  `ksm-measurement.csv`.
- Other cards built and tested on helios during the whole run. Their load is
  part of every number: the 1-minute load average went from 2.3 to 68.5 (column
  `load1`). `MemAvailable` moved by several GiB because of those other jobs, so
  the saving below is read from `pages_sharing`, not from host free memory.

Phases for each clone count:

| Phase | KSM | What |
|---|---|---|
| settle | `run=0` | 120 s (Linux) or 300 s (Windows) after `up --wait` |
| off-idle | `run=0` | 120 s idle |
| on-idle-scan100 | `run=1`, `pages_to_scan=100` | 300 s, the kernel default rate (100 pages every 20 ms, about 19.5 MiB/s) |
| on-idle-scan1000 | `run=1`, `pages_to_scan=1000` | until 2 full scans are done and `pages_sharing` changes less than 1% over 4 samples (at most 600 s Linux, 1500 s Windows) |
| on-idle-steady | the same | 120 s |
| on-load | the same | 360 s of light load in every clone |
| off-load | `run=2` until nothing was merged, then `run=0` | 180 s of the same load |

The light load: Linux wrote 64 MiB of `/dev/urandom` to `/dev/shm` and ran
`md5sum /usr/bin/*` every 5 s. Windows filled a 64 MiB array with random
bytes and hashed 300 files of `System32` every 5 s, in PowerShell through
`vmlab exec`. The Windows load was heavier than intended: in the 4-clone run
the guests used 1.1 to 1.4 vCPUs each, partly because of their own work
after boot.

## Results

`saved` is `pages_sharing` times 4 KiB: the RAM that merging saved. KSM does
not lower `VmRSS`, because a merged page counts in the RSS of every process
that maps it. `ksmd` CPU is the percentage of one host CPU over the phase.

| OS | Clones | Phase | Guest RSS sum, MiB | pages_shared | pages_sharing | Saved, MiB | Saved, % of RSS | ksmd CPU, % | Full scans | load1 |
|---|---:|---|---:|---:|---:|---:|---:|---:|---:|---|
| Linux | 4 | off-idle | 2872 | 0 | 0 | 0 | 0 | 0.0 | 0 | 4.2-4.9 |
| Linux | 4 | on-idle-scan100 (300 s) | 2750 | 87966 | 308935 | 1207 | 44 | 1.2 | 2 | 2.9-4.7 |
| Linux | 4 | on-idle-scan1000 (75 s) | 2751 | 88033 | 310424 | 1213 | 44 | 4.8 | 8 | 2.5-3.0 |
| Linux | 4 | on-idle-steady | 2751 | 88063 | 310599 | 1213 | 44 | 2.1 | 21 | 2.3-2.5 |
| Linux | 4 | on-load | 3469 | 120725 | 410764 | 1605 | 46 | 2.5 | 50 | 2.3-14.9 |
| Linux | 4 | off-load | 3535 | 0 | 0 | 0 | 0 | 0.0 | 0 | 12.6-34.2 |
| Linux | 8 | off-idle | 6453 | 0 | 0 | 0 | 0 | 0.0 | 0 | 11.2-15.4 |
| Linux | 8 | on-idle-scan100 (300 s) | 6512 | 0 | 0 | 0 | 0 | 0.3 | 0 | 12.8-33.7 |
| Linux | 8 | on-idle-scan1000 (90 s) | 6281 | 130630 | 830431 | 3244 | 52 | 11.3 | 3 | 7.4-12.8 |
| Linux | 8 | on-idle-steady | 6286 | 130578 | 832616 | 3252 | 52 | 4.7 | 8 | 6.2-7.4 |
| Linux | 8 | on-load | 7130 | 130306 | 978307 | 3822 | 54 | 2.7 | 21 | 6.2-10.3 |
| Linux | 8 | off-load | 7235 | 0 | 0 | 0 | 0 | 0.0 | 0 | 4.1-8.3 |
| Windows | 4 | off-idle | 12661 | 0 | 0 | 0 | 0 | 0.0 | 0 | 27.1-34.9 |
| Windows | 4 | on-idle-scan100 (300 s) | 12866 | 0 | 0 | 0 | 0 | 0.2 | 0 | 27.1-66.3 |
| Windows | 4 | on-idle-scan1000 (616 s) | 16417 | 730777 | 2224481 | 8689 | 53 | 13.7 | 7 | 24.6-68.5 |
| Windows | 4 | on-idle-steady | 16525 | 692283 | 2017354 | 7880 | 48 | 6.5 | 8 | 16.0-24.6 |
| Windows | 4 | on-load | 16574 | 320313 | 921656 | 3600 | 22 | 10.9 | 13 | 15.8-17.6 |
| Windows | 4 | off-load | 16111 | 0 | 0 | 0 | 0 | 0.0 | 0 | 16.1-19.9 |
| Windows | 8 | off-idle | 28546 | 0 | 0 | 0 | 0 | 0.0 | 0 | 9.5-13.8 |
| Windows | 8 | on-idle-scan100 (300 s) | 29118 | 0 | 0 | 0 | 0 | 0.5 | 0 | 9.8-27.3 |
| Windows | 8 | on-idle-scan1000 (398 s) | 28443 | 1041369 | 3875615 | 15139 | 53 | 17.2 | 2 | 20.1-41.0 |
| Windows | 8 | on-idle-steady | 28751 | 947266 | 3714778 | 14511 | 50 | 12.7 | 3 | 24.8-42.4 |
| Windows | 8 | on-load | 29580 | 801345 | 3040003 | 11875 | 40 | 11.5 | 5 | 19.2-29.3 |
| Windows | 8 | off-load | 29750 | 0 | 0 | 0 | 0 | 0.0 | 0 | 21.1-27.3 |

Resident size per VM with KSM off, idle: Linux 703 to 744 MiB (4 clones) and
706 to 905 MiB (8 clones), Windows 3150 to 3184 MiB (4 clones) and 3060 to
4043 MiB (8 clones). Under load it rose to 874 to 934 MiB (Linux) and 4005 to
4187 MiB (Windows). In the 4-clone Windows run the guests' own background work
after boot raised each RSS from 3.15 to 4.1 GiB during the scan1000 phase.
That is why the Windows RSS sum grows between off-idle and on-idle-scan1000.

In the 8-clone Windows run each clone held 2036 to 2599 MiB of merged pages
(`ksm_merging_pages`), so no single clone dominates the saving.

## Findings

- F1: The saving grows with the clone count. Idle Linux saved 1.2 GiB at 4
  clones and 3.3 GiB at 8 clones. Idle Windows saved 7.9 to 8.7 GiB at 4
  clones and 14.5 to 15.1 GiB at 8 clones. For each clone that is 300 to 400
  MiB (Linux) and 1.8 to 2.2 GiB (Windows). A large part is pages a guest
  zeroed and never used, because `pages_sharing` is 2.9 to 6.4 times
  `pages_shared`. Windows zeroes most of its RAM at boot.
- F2: Load lowers the saving on Windows but not on Linux. Windows fell from
  50% idle to 22% (4 clones) and 40% (8 clones). Linux stayed at 46 to 54%,
  because the guests read the same files into identical page cache pages.
- F3: At the kernel default `pages_to_scan=100` with `sleep_millisecs=20`,
  KSM scans about 19.5 MiB/s, and it merges a page only at the second scan
  that finds it unchanged. A full scan of 2.75 GiB (4 Linux clones) took
  about 140 s. That run merged 1.2 GiB within 300 s. 6.4 GiB (8 Linux) or
  12.6 GiB and more (Windows) did not complete one full scan in 300 s.
  At this rate, 8 Windows clones need about 25 minutes per full scan, so a
  large lab would see its first saving after about 50 minutes.
- F4: At `pages_to_scan=1000` (about 195 MiB/s) every run converged in 75 to
  616 s. `ksmd` used 4.8 to 17.2% of one CPU while converging, 2.1 to 12.7%
  idle after that, and 2.5 to 11.5% under load. The cost grows with the
  mergeable RAM: 2 to 5% for the Linux clones and 7 to 17% for the Windows
  clones. At the default rate `ksmd` used under 1.2%.
- F5: Merging and unmerging are fast enough for a host operator to switch.
  `run=2` unmerged up to 11.6 GiB within 10 s. Host `MemAvailable`
  fell by 9.3 GiB in that step of the 8-clone Windows run. That agrees in
  direction with the saving, but other jobs on helios also changed it.
- F6: `general_profit`, which subtracts the per-page metadata of KSM, was
  about 3% below the raw saving (for example 14076 of 14511 MiB). Before the
  first merge it is negative, about -85 MiB for 6 to 13 GiB of scanned RAM.

## Recommendation

- R1: Keep the default of `ksm` at `false`. The saving is real, and for
  Windows clones it is about half of their RAM. But page merging is a
  cross-VM side channel (PRD §5.2, the manual's warning on `ksm`), and vmlab
  runs malware samples and untrusted guests. A default of `true` would also
  do nothing on a host that keeps `run=0`, which is the value helios had
  before this card.
- R2: Tell users who turn it on to raise the host's `pages_to_scan`. At the
  kernel default it takes tens of minutes before a Windows lab or a large
  Linux lab sees any saving (F3). `pages_to_scan=1000` with
  `sleep_millisecs=20` gave the full saving in under 11 minutes for about
  2 to 17% of one CPU (F4). The manual entry for `ksm` could name this value.
- R3: A lab of many Windows clones is where `ksm = true` pays most: 2 GiB
  for each 4 GiB clone at idle. For a few small Linux clones the saving is
  300 to 400 MiB for each clone.

Not measured: `use_zero_pages=1` (it would merge the zeroed pages with the
kernel zero page and could lower the `ksmd` cost), machines with shares or
VFIO (KSM does not apply to them), and hosts with more than one NUMA node.
