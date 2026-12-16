# vmlab-agent-legacy

The in-guest agent for operating systems that cannot run `vmlab-agent`
(PRD §7.4): NT4 through XP/2003, Windows 95/98/ME, DOS, and Linux too old
for virtio-serial. It speaks the same wire protocol (`guest/agent-proto`,
version 2) over a 16550 UART on COM1 — the `agent_transport = "isa-serial"`
profile setting — and the lab daemon drives it through the same socket and
the same client, so readiness, `vmlab exec`, the graceful stop ladder and
`os_info` work unchanged.

Shutdown requires `powerdown`, `reboot` or `halt`. The agent rejects an
invalid or missing mode before acknowledging shutdown. DOS issues a disk
reset (INT 21h AH=0Dh) to flush buffers before reboot or power-off.
On DOS, `halt` also powers off.

The agent sends a NUL on its first idle pass and about once a second while
idle. It measures elapsed time so coarse Windows timer ticks do not stretch
the interval beyond the host's two-second probe. The host waits for this
marker before sending its hello, with a timed fallback for older agents.

It advertises two features, `exec` and `set_time` (§7.3).
Every other open (terminal, fileops, tail, watch, eventlog) is refused by
name on the channel that asked, which is
what the host's feature ladder (§19.4) needs to degrade truthfully:
`vmlab shell` and `vmlab cp` say what is missing rather than hang. A `logon` on an exec is refused too — nothing here mints one; every
command runs as the agent's own identity (§19.2's floor).

Control JSON is limited to 256 tokens and eight nested containers including
the root. The DOS build reserves a 64 KiB stack. Channel IDs and output
credit are unsigned 32-bit values. A window adjustment that exceeds that
range fails without changing credit. Windows rejects overlong UTF-8 before
converting exec strings to the guest code page.

## Why C

Rust has no supported target for XP, 9x or DOS. The agent is C89 in one
source tree so a single core builds for every target:

| target key       | guests                | toolchain                         | binary                    |
|------------------|-----------------------|-----------------------------------|---------------------------|
| `windows-nt-x86` | NT4, 2000, XP, 2003   | mingw-w64 i686, static CRT        | `vmlab-agent-legacy.exe`  |
| `windows-9x-x86` | 95, 98, ME            | OpenWatcom v2, `win95` system     | `vmlab-agent-legacy.exe`  |
| `dos-i386`       | MS-DOS, FreeDOS       | OpenWatcom v2, DOS/32A bound in   | `VMLABAGT.EXE`            |
| `linux-x86`      | old 32-bit Linux      | host `cc -m32 -static`            | `vmlab-agent-legacy`      |

`../build-agent-legacy.sh` builds them into `guest/dist/agent/<key>/` with
a `VERSION` stamp (`VERSION-legacy` for `linux-x86`, whose directory the
Rust agent's 32-bit build shares), skipping targets whose toolchain is absent
unless `VMLAB_REQUIRE_ALL_TARGETS=1`. The conformance tests compile their own
host binary rather than using this one. OpenWatcom is
found through `$WATCOM`, else `~/.local/opt/open-watcom-v2` (unpack the
project's `ow-snapshot.tar.xz` there).

## Layout

- `src/wire.[ch]` — the frame layer: the 13-byte header, and a decoder that
  resynchronises on the magic (a serial line can drop or replay bytes across
  an online snapshot restore) and restarts on a hello found inside a frame
  the host was cut off in.
- `src/json.[ch]` — a tokenizer and writer for the handful of control
  messages this agent answers. No allocation, no dependency.
- `src/agent.c` — the core: one polling loop that decodes frames, dispatches
  control messages, and pumps every live exec's pipes under the protocol's
  credit windows. No threads, so it runs under a DOS extender unchanged.
- `src/plat.h` — what the core needs from a platform: a pollable port, a
  child with pollable pipes and a non-blocking stdin queue, OS info, and a
  shutdown.
- `src/plat_win32.c` — NT and 9x from one source. ANSI APIs throughout;
  the SCM service entry points, `InitiateSystemShutdown` and
  `RegisterServiceProcess` are resolved at run time so the same code loads
  on either family. Child stdin is written from a helper thread, the one
  thing Win32 anonymous pipes cannot do without blocking.
- `src/win32_proc.h` — the polling loop releases an exec without waiting
  for the stdin thread. If a descendant keeps the pipe open without reading,
  the thread retains the pipe and shared state until its write returns.
- `src/win32_support.h` — the Win32 port and service lifecycle, tested on
  the host against stub calls (`tests/win32_support.c`): typed registry
  reads, one agent per port (a named mutex, so a 9x reinstall starts no
  second agent), the Windows 95 serial mouse reclaim for the agent's port
  only, and the NT service stop, which the loop's thread carries out.
- `src/plat_dos.c` — the UART polled directly; an exec runs synchronously
  with stdout and stderr captured to files and streamed back afterwards.
  `src/dos_support.h` handles startup registration and direct program
  execution. Use `COMMAND.COM /C` for built-ins, redirection or batch files.
  APM power-off uses a DPMI real-mode call.
- `src/plat_posix.c` — `--listen <socket>` for the conformance tests
  (`src/labd/legacy_agent_tests.rs` compiles and drives it with the daemon's
  own client), and `--port /dev/ttyS0` for a Linux guest.

## What it does not do, on purpose

- **No file transfer.** QEMU times UART transmit to the baud rate, roughly
  11 KB/s at 115200; the host's feature ladder refuses `vmlab cp` by name.
- **No streaming on DOS.** DOS runs one program at a time: output arrives
  after the command exits, stdin is acknowledged and discarded, and the
  agent answers nothing else while the command runs — the host sees latency,
  not a lost agent. The agent is the foreground program; the guest is the
  agent while it runs.
- **No identity.** The NT build runs as an SCM service under SYSTEM; the 9x
  build is a RunServices process; DOS has no accounts at all.

## Installing on NT

`install-nt.cmd` on the bootstrap ISO makes `C:\vmlab`, runs
`vmlab-agent-legacy.exe --secure-dir C:\vmlab` from the ISO, copies the
binary in, runs `--secure-dir` again and registers it with `--install`. The service runs as SYSTEM, so
`--secure-dir` makes Administrators the owner of the directory and of what
is in it, and leaves full control for Administrators and SYSTEM and no entry
for anyone else. Without it the directory keeps what the root of `C:` hands
down, which on NT4 and Windows 2000 is full control for Everyone. On a FAT
volume there are no permissions to set: it prints a warning and the install
goes on. An install by hand needs the same step before `--install`.

## Running by hand

```
vmlab-agent-legacy.exe --console [--port COM1] [--log file]   (Windows)
VMLABAGT [--port COM1] [--install startup.bat]                 (DOS)
vmlab-agent-legacy --port /dev/ttyS0                           (Linux)
vmlab-agent-legacy --listen /path/agent.sock                   (host tests)
```
