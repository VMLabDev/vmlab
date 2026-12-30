# Server mode T3: the client program in WSL

In server mode a small vmlab program runs in the background on the client and serves
files and ports (the "client program" of [DESIGN.md](DESIGN.md)). WSL can stop itself
when no window is open. This document says when that happens, how the client program
stays alive, and how it opens a port that a Windows browser reaches.

Codes: `WS` rule for the design, `L` limit.

## Recommendation

**The first vmlab command that needs a server starts the client program, on WSL and on
normal Linux. There is no systemd unit, no lingering and no change of a setting.** Only
the way to start it differs:

- **WSL:** through `wslg.exe`, a part of WSL that starts a Linux program without a
  window. The client program itself is the program that it runs:

  ```sh
  /init "/mnt/c/Program Files/WSL/wslg.exe" wslg.exe -d "$WSL_DISTRO_NAME" -u "$USER" --cd / -- <client program>
  ```

  `/init` is the program of WSL that starts Windows programs. The kernel calls it by
  itself for an `.exe`, but not always (L3), so vmlab names it.

  Windows then counts `wslg.exe` as a user of the distribution, and WSL stays up for as
  long as the client program runs. When the client program ends, `wslg.exe` ends too,
  and WSL can stop as always. It needs no administrator, and the user sees no window.
- **Normal Linux:** in a systemd scope of its own, as the supervisor starts today (PRD
  §3.1), or in a session of its own when there is no systemd.

It ends 60 s after nothing needs it, as the design says already. After a restart or a
sign-out of the client, the next vmlab command starts it again. Until then the
folders and ports of a running lab are away, as after a cut connection.

On normal Linux the scope ends when the last session of the user ends, as the
supervisor's scope does (PRD §3.1). That matches the sign-out of Windows. An account that
starts without a login (`loginctl enable-linger`) is the exception: its scope outlives the
sign-out, and the client program ends by itself 60 s after nothing needs it.

A systemd user unit is no answer on WSL: systemd does not keep WSL alive, with or
without lingering. On normal Linux it would work, but it would run a program that
nobody needs, and need lingering to do more than the start by a command.

## How it was tested

A Windows 11 guest (24H2, build 26100.1742) of vmlab with `nested = true`, WSL 3.0.5
(kernel 6.18) and Ubuntu 24.04, with a normal user who is no administrator. The main
cases were repeated with WSL 2.7.14, the newest version of the 2.7 line, with the same
results. The program under test holds a TCP connection to a second machine, sends one
line a second, and connects again by itself. The second machine noted when it fell
silent. The reasons come from the source of WSL, which is public. Normal Linux was not
tested: vmlab starts its supervisor this way there already.

## 1. How long a background program lives

WSL counts Windows processes, not Linux ones. When the last Windows process that uses
a distribution has ended, WSL stops the distribution after 15 s
(`instanceIdleTimeout`). When the last distribution has stopped, it stops the WSL
machine after 60 s (`vmIdleTimeout`, 61 s measured). So the distribution ends the
program, and the machine follows.

All rows use the default settings. The program was started with `setsid nohup`, except
in the rows with a service.

| Started from | Then | Result |
|---|---|---|
| A command, with systemd in WSL | the command ends | lives on (280 s, then we ended it) |
| A command, without systemd | the command ends | lives on (535 s, then `wsl --shutdown`) |
| A command, in a scope (`systemd-run --user --scope`) | the command ends | lives on (263 s, then `wsl --shutdown`) |
| A window of Windows Terminal | the shell ends by `exit` | lives on (92 s, then we ended it) |
| A window of Windows Terminal | the window is closed with X | dead after 15 to 23 s |
| A window of the classic console | the window is closed with X | dead after 16 s |
| A systemd user service, no lingering | the last command ends | dead after 15 s |
| A systemd user service, with lingering | the last command ends | dead after 16 s (2.7.14: 21 s) |

When a shell ends and leaves a program behind, WSL leaves a hidden process
`wslhost.exe` for that shell, and it holds the distribution. A systemd service is not
a child of such a shell, so nothing holds it. When the window is closed with X, that
`wslhost.exe` ends together with `wsl.exe`. So `setsid nohup` alone is right only for users who
never close a window.

- L1: At the stop of a distribution a systemd service or scope gets `SIGTERM`. A
  program outside of one got no signal at all.

## 2. What keeps it alive

"Closed with X" is the hard case, in the default settings.

| Way | Alive after X | Administrator | What the user sees |
|---|---|---|---|
| `wslg.exe` runs the program, started from inside WSL | yes | no | nothing. The Task Manager shows `wslg.exe` |
| `wslg.exe` holds the distribution with a `sleep`, next to the program or from inside a systemd service | yes | no | nothing. It must be ended when the program ends |
| `powershell.exe` starts a hidden `wsl.exe` that runs the program | yes (2.7.14) | no | nothing |
| systemd user service with lingering | no | no in Windows. `loginctl enable-linger` needs the name of the user as an argument | nothing |
| `.wslconfig` with `[general] instanceIdleTimeout=-1` and `[wsl2] vmIdleTimeout=-1` | yes, also for a systemd service | no | the memory of WSL stays in use until `wsl --shutdown`, for all distributions |
| `wsl.conf` | has no setting for it | | |

- `wslg.exe` worked in the NAT mode and in the mirrored mode, with
  `guiApplications=false`, with a user who is not the default user of the distribution,
  and from a systemd service.
- L2: `[interop] enabled=false` in `/etc/wsl.conf` turns off the start of Windows
  programs. Then `wslg.exe` did nothing and gave no error, also through `/init`.
- L3: On WSL 2.7.14 Linux could not start any `.exe` ("Exec format error") after another
  distribution with systemd had stopped. Its shutdown removes an entry of the kernel
  that all distributions share (`WSLInterop` in `/proc/sys/fs/binfmt_misc`). WSL 3.0.5
  protects the entry. Started through `/init`, as in the recommendation, `wslg.exe` and
  `curl.exe` worked without it.
- vmlab does not change `.wslconfig`: it belongs to the user and works for all
  distributions.

## 3. Sleep, network and shutdown

| Event | What happens | How the program notices |
|---|---|---|
| Windows loses the network for 15 s | the connection is dead without an error | its own time limit. Connected again 1 s after the network was back |
| Windows gets another address | the same, or `ECONNRESET` | the same. Connected again after 5 s, of which 4 s are the time limit of the test program |
| The whole computer stands still for 60 s | the program, WSL and the connection go on | the wall clock, `CLOCK_MONOTONIC` and `CLOCK_BOOTTIME` all jump by 60 s |
| `wsl --shutdown` | all distributions end | see L1. It does not come back by itself, the next command must start it |
| Sign-out of Windows | all distributions end within 3 s, also with `wslg.exe` | the same |
| Restart of Windows | nothing of WSL runs after it | the same |

**Sleep was not tested.** With the Windows hypervisor running, Windows in a nested
machine offers no sleep state ("The hypervisor does not support this standby state").
The row with the computer that stands still is a stand-in: the guest was frozen from
outside.

### A short check on a real Windows computer

1. Open Ubuntu in Windows Terminal and run this. It writes one line a second with
   the time, the uptime and the number of the boot:

   ```sh
   cat > ~/t3.sh <<'E'
   while sleep 1; do echo "$(date +%T) up=$(cut -d' ' -f1 /proc/uptime) boot=$(cut -c1-8 /proc/sys/kernel/random/boot_id)"; done > ~/t3.log
   E
   cd / && setsid nohup /init "/mnt/c/Program Files/WSL/wslg.exe" wslg.exe -d "$WSL_DISTRO_NAME" -u "$USER" --cd / -- bash ~/t3.sh >/dev/null 2>&1 </dev/null &
   ```

2. Close the window with X. Wait 2 minutes. Put Windows to sleep for 5 minutes and wake
   it. Wait one minute.
3. Open Ubuntu again and run `tail -n 400 ~/t3.log`. Good: the lines go on after the
   sleep with the same `boot`, and there is no gap before it. Write down how far the
   time and `up` jump at the gap. Then run `pkill -f t3.sh`.

## 4. A port that a Windows browser reaches

No case needs an administrator. The Windows browser uses `http://localhost:<port>` or
`http://127.0.0.1:<port>`.

| The program in WSL listens on | NAT mode (default) | Mirrored mode |
|---|---|---|
| `127.0.0.1` | reached | reached |
| `0.0.0.0` | reached, and also at the address of WSL | reached |
| `::1` | reached | **not reached** |
| `::` | reached | reached |
| `127.0.0.2` | not reached | not reached |
| A port that a Windows program has already | **no error, and the browser gets the Windows program** | `Address already in use` |
| A port below 1024 | needs root in WSL | the same |
| From another computer in the network | not reached | not reached, with the default firewall of WSL |

## 5. What the design must respect

- WS1: On WSL the client program is started through `/init` and `wslg.exe`, detached, with
  `-d`, `-u` and `--cd /`. `wslg.exe` ends with the client program, so nothing has to
  clean up. It is below `Program Files\WSL` of the Windows drive, and the drive can be
  mounted at another place than `/mnt/c`, so vmlab looks for it (`wslpath`).
- WS2: The command that starts it waits for the local socket of the client program, with
  a time limit. When it does not come (L2, or no `wslg.exe`), the command starts it as on
  normal Linux and says one time that folders and ports go away when the window is closed.
- WS3: vmlab sees that it runs in WSL by `WSL_DISTRO_NAME` or by `microsoft` in
  `/proc/sys/kernel/osrelease`, and takes the name of the distribution from
  `WSL_DISTRO_NAME`.
- WS4: The client program can end without a signal. What it must not lose is on disk
  before it is needed, and a new start must cope with an old socket file.
- WS5: It has its own sign of life on the connection. WSL reports no loss of the network
  and no new address. A jump of the clock is no reason to give the connection up: it can
  still work after a pause.
- WS6: A port forward opens on `127.0.0.1`, never only on `::1`.
- WS7: In the NAT mode a used Windows port gives no error. The client program must look
  for itself: it opens the port, asks through Windows if its own answer comes back (for
  example with `curl.exe`, started through `/init` too), and reports the port as taken if
  not.
- WS8: The program opens its log file itself. What it gets as its output is a pipe through
  `wslg.exe` to the command that started it, and that breaks when the terminal of this
  command is closed. The program goes on, and a line that it cannot write must not stop it.
