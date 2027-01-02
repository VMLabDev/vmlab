# Windows install: the design

> **Not built.** This is the design for vmlab on Windows through WSL 2. Until it is released,
> [the manual](../../manual/) describes the install that exists.

One PowerShell script sets up WSL 2, installs vmlab in it with `install.sh`, and puts a command
`vmlab` on Windows that runs vmlab in WSL. It builds on the [machine
install](../machine-install/DESIGN.md) and on what was measured for [server mode in
WSL](../server-mode/t3-wsl.md).

Each rule has a code, and the number in brackets is the part of the work that builds it and its
test: 2 the command and the life of a lab, 3 the installer, 4 update, upgrade and removal, 5 manual
and release, 6 proof in virtual machines. When the code or Windows shows that a rule is wrong, the
part that finds it changes the rule here and says why.

## 1. The answers in short

| | Question | Answer | Rules |
|---|---|---|---|
| Q1 | Keep a lab alive | The supervisor in WSL holds the distribution through `wslg.exe` while a machine runs | H1 to H5 |
| Q2 | The command | A small `.exe`, not a `.cmd`, which changes words and runs what follows an `&`. Without a signature Smart App Control blocks it | C1 to C6 |
| Q3 | Folder and paths | The command hands over the Windows folder, and vmlab translates it and each word that is a path | F1 to F5 |
| Q4 | Where labs live | In the home of the user in WSL. In `C:\` the command works and says once that it is slow | F6, F7 |
| Q5 | Console and ports | Both work through WSL without a new part | H6, H7 |
| Q6 | Fast path | One line, no error | I9 |
| Q7 | Update | The same line again. vmlab first, then the command | U1 to U4 |
| Q8 | Distribution | Ubuntu 24.04 from Canonical, 371 MB, pinned by SHA-256. `unattended-upgrades` is on | D1 to D6 |
| Q9 | Chain of trust | `install.sh --fetch` checks the command in WSL, and Windows compares the hash again | T1 to T5 |
| Q10 | Windows 10, Arm | Refused, each with its reason | X1, X2 |
| Q11 | Company computers | A text for each block, and no way around it | X3 to X8 |
| Q12 | x86 VM in the Windows VM | Not possible on the test host. An aarch64 VM runs there | section 11 |
| Q13 | Too early | The script looks for two files in the release before it changes anything | I2 |
| Q14 | The way back | A copy with `wsl --export` before the upgrade. It stops that distribution | B1 to B5 |

## 2. What goes where

| Path | Content |
|---|---|
| `https://vmlab.io/install.ps1` | The installer for Windows, beside `install.sh` |
| `C:\Program Files\WSL\` | WSL, a package of Microsoft, for all users |
| `%LOCALAPPDATA%\Programs\vmlab\vmlab.exe` | The command. This folder is in the `PATH` of the user |
| `%LOCALAPPDATA%\Programs\vmlab\distribution` | One line: the id of the distribution (C5) |
| `%LOCALAPPDATA%\Programs\vmlab\unfinished` | One line, only while the distribution is not finished: the folder of its disk (D6) |
| `%LOCALAPPDATA%\wsl\vmlab-<random id>\ext4.vhdx` | The disk of the distribution. The script picks the folder (D6) |
| `/usr/local/lib/vmlab/` in WSL | vmlab, as in the machine install |
| `/usr/local/lib/vmlab-setup/cosign` in WSL | The cosign of T3 |

WSL registers a distribution for one Windows user. So all of this except WSL itself belongs to one
user, and a second user of the computer runs the script again.

## 3. A lab goes on when all windows are closed (Q1)

WSL counts Windows programs and not Linux ones. 15 s after the last one that uses a distribution has
ended, it stops the distribution, also with a systemd unit and lingering.

- **H1.** The supervisor holds its distribution while at least one machine of the user runs, in any
  lab. It starts one process for this, and WSL counts the `wslg.exe` around it:

  ```sh
  /init "<Program Files>/WSL/wslg.exe" wslg.exe -d "$WSL_DISTRO_NAME" -u "$USER" --cd / -- /usr/local/bin/vmlab __wsl-hold <socket>
  ```

  It sets `WSL_INTEROP=/run/WSL/1_interop` for this process, the socket of the distribution. With
  the socket of the shell that started the lab, `/init` stays after the end, and the distribution
  never stops. When the process ends at once with an error, vmlab tries once more with the variable
  as it was, and then H3 counts. (The first way fails after the Windows logon that started WSL has
  ended.) `<socket>` is the path of the socket of the supervisor in hexadecimal digits, because the
  words pass through a command line of Windows and a shell. The rest is as WS1 of
  [t3-wsl.md](../server-mode/t3-wsl.md) says. The client program starts by the same code
  (`src/wsl.rs`), with both ways. *Test (2):* unit test of the words and the variable. VM, from the
  desktop of the user and not through the agent of the machine: all windows closed, the machines run
  10 minutes later. After `vmlab down` the distribution stops in 30 s, also after a console was
  open.
- **H2.** `vmlab __wsl-hold` connects to the socket of the supervisor and ends when this connection
  ends. So it cannot outlive a supervisor that was killed. The supervisor closes it when the last
  machine has stopped. It knows that from the lab daemons: each has one connection to it for each
  machine that runs, and opens it again at a new supervisor, because labs go on without one. *Test
  (2):* kill the supervisor, and the process is gone.
- **H3.** The hold begins before the command that started the machine returns, and a machine that
  starts counts as running. When it cannot begin (`wslg.exe` is missing, or `[interop]` is off in
  `/etc/wsl.conf`), the lab starts, and the command says one time: "WSL stops this lab about 15
  seconds after the last window of WSL is closed", with the reason. *Test (2):* interop off.
- **H4.** It is in the supervisor and not in the command of Windows, so a lab that was started from
  a shell in WSL lives as long. The unit of the machine install changes nothing: it starts the
  supervisor with the distribution, and a supervisor without a machine holds nothing. A supervisor
  that a command starts must not be a child of its shell: then `/init` of that shell stays as long
  as the supervisor, Windows keeps a `wslhost.exe` for it, and the distribution never stops (seen in
  part 2). So in WSL a command starts it with `systemd-run --user --wait -- vmlab daemon start`, and
  it becomes a child of systemd as with the unit. Without systemd in the distribution this does not
  work, and the distribution stays until `vmlab daemon stop`. The client program of server mode
  keeps its own `wslg.exe`. *Test (2):* a lab started by each way.
- **H5.** A unit gives its programs no `WSL_DISTRO_NAME`, and the unit can start the supervisor. So
  vmlab takes the name from the variable, and without it from `wslpath -w /`, which ends with it.
  *Test (2):* the supervisor of the unit holds.
- **H6.** `vmlab console` opens its window through WSLg, also when it is started from PowerShell or
  cmd: `--exec` gives the variables `DISPLAY` and `WAYLAND_DISPLAY` too. A window alone does not
  keep the distribution, and it needs no hold of its own, because the machine has one (H1). *Test
  (2):* the console from PowerShell, then the PowerShell window closed.
- **H7.** Forwarded ports stay as they are. They open on `127.0.0.1`, and Windows passes its own
  `127.0.0.1` on. In the NAT mode a port that a Windows program has already gives no error. So for
  each port that a lab forwards on WSL, vmlab asks through Windows who answers, as the client
  program does (`src/client_ports/windows.rs`, WS7), and warns with the port and the lab. It warns
  only, because the port can be meant for programs in WSL. A forward opens when its machine is
  ready, and `up` returns before that. So `up` asks for the fixed ports of the lab file too. For a
  forward that opens later the warning is in the log of the lab, as the event
  `forward.taken_on_windows`, and in `vmlab status`. *Test (2):* a Windows program on the port.

A sign-out, a restart of Windows and `wsl --shutdown` end all machines. The manual says so (5).

## 4. The command (Q2)

- **C1.** It is `vmlab.exe`, a console program without a library of its own, built by the normal
  build with the toolchain of the Windows agents. It starts `wsl.exe` by its full path:
  `%ProgramFiles%\WSL\wsl.exe`, as the registry names it, and without that the one in `System32`. It
  never looks for a program by its name, and it never starts one from the current folder. *Test
  (2):* a `wsl.exe` in the current folder is not used.
- **C2.** The words go over as they came, each quoted by the rules of Windows: `--distribution-id
  <id> --cd / --exec /usr/local/bin/vmlab <words>`. `--exec` keeps the shell of WSL out. Only the
  path of `vmlab.exe` itself as the first word is left out: PowerShell 5.1 puts it there at times,
  when the present folder is in WSL and the distribution has to start first (seen in part 2).
  *Test (2):* the 36 words of section 11, from the three shells, and the quoting alone as a unit
  test in `just ci::check`.
- **C3.** PowerShell 5.1 damages some words before a program starts: an empty word is gone, a `"`
  inside a word is lost, and a word with a space and a `\` at its end swallows the next one. No
  command can repair that. The manual names it, with `\"` and PowerShell 7 as the ways (5).
- **C4.** The exit code is the one of vmlab. Input and output are the handles of the caller, with no
  copy in between. Ctrl-C does not end the command, only vmlab gets it and decides. When `wsl.exe`
  itself cannot run, the exit code is 127, with a text of the command. *Test (2):* binary data
  through a pipe, Ctrl-C, size and colours in a pseudo-console.
- **C5.** The distribution is named by its id and not by its name, so a rename does no harm. When
  the id is gone, the command says that the distribution was removed and names the installer. It
  never falls back to another one. *Test (2):* a renamed and a removed distribution.
- **C6.** It hands one fact over beside the words, in the variable `VMLAB_WINDOWS` through `WSLENV`:
  the number of this contract (1), a colon, and the current folder. What the user has in `WSLENV`
  stays, and the command adds its own entry `VMLAB_WINDOWS/u`. *Test (2):* a folder with a space,
  `ü` and Japanese letters. A unit test for `WSLENV` without an entry, with others, and with an old
  one of this name.

What Windows does with an `.exe` that has no signature is in X6.

## 5. Folders and paths (Q3, Q4)

- **F1.** The command starts vmlab in `/`, and vmlab goes to the folder of `VMLAB_WINDOWS` itself,
  by `wslpath -u`. When this fails, vmlab stops with exit code 2 before it does anything else.
  `wsl.exe --cd` must not be used: for a folder that it cannot translate it prints one line, goes to
  the home and **still runs the command**, and `vmlab destroy` would then act on another lab. vmlab
  removes `VMLAB_WINDOWS` from its environment after it has read it: with the folder and the words
  translated (F4) it starts itself again in its place, without the variable. So no supervisor,
  script or guest command gets it, and a vmlab that one of them starts takes its folder from Linux.
  It takes its entry out of `WSLENV` too, and its own hidden programs, such as `vmlab __wsl-hold`,
  do not read the variable: Windows gives the environment of the first `vmlab.exe` to a program that
  is started from Linux while that command runs, and part 2 saw the hold end with exit code 2 by it.
  *Test (2):* a network drive, a `subst` drive and a drive that is not mounted in WSL. No command
  runs. A test with a made-up `wslpath` for the variable, in `just ci::check`.
- **F2.** Before that the command asks Windows for the real path of the folder
  (`GetFinalPathNameByHandle`). So a `subst` drive, and the `Z:` that cmd makes at a `pushd` to
  `\\wsl.localhost\...`, become the real folder. `\\wsl.localhost\<name>\home\...` of the own
  distribution becomes `/home/...`. *Test (2):* each of these.
- **F3.** A network folder and the folder of another distribution are refused: "vmlab cannot use the
  folder ... . It is on the network. Go to a folder on this computer, best in the home of WSL:
  \\wsl.localhost\<name>\home\<user>". In PowerShell a place that is no folder, such as `HKCU:\`,
  leaves the last real folder in use, as for each program.
- **F4.** Only vmlab knows which word is a path: each has its own type in the definition of the
  command line. So vmlab translates there, when `VMLAB_WINDOWS` is set: a word with a drive (`C:\x`,
  `C:/x`), with `\\` at its start, or with a `\` in a relative path. Words behind `--`, names of
  machines and paths in a guest stay as they are. For `vmlab cp` a single letter with `:\` is a
  drive and no machine. Without `VMLAB_WINDOWS` nothing changes, because `\` is a letter of a file
  name on Linux. *Test (2):* a unit test that goes through every argument with a path, so a new one
  needs a decision.
- **F5.** Paths in a lab file are not translated. vmlab says for `C:\...` in one that it needs the
  form `/mnt/c/...`. Output shows the paths of Linux. *Test (2):* unit test.
- **F6.** Labs belong in the home in WSL. The last text of the installer shows the folder
  `\\wsl.localhost\<name>\home\<user>` and says that Explorer and editors open it. The command makes
  no folder and has no default one, because a lab is found by the current folder on Linux too.
- **F7.** In a lab on a Windows drive, `up` and `template build` say once for each lab: "This lab is
  on a Windows drive. That is slow, and the disks of its machines are there too. Better:
  \\wsl.localhost\...". They go on. *Test (2):* once and not twice. (S1 measured 17 ms for each
  small file there, and changes of files are not reported.)

## 6. The installer (Q6, Q13)

It is started with one line in PowerShell, 5.1 or 7:

```powershell
irm https://vmlab.io/install.ps1 | iex
```

With options: `& ([scriptblock]::Create((irm https://vmlab.io/install.ps1))) -Pre`. The script is
plain ASCII, one function that is called on its last line, so a download that was cut off does
nothing. It never ends the window of the user. Its result is in `$LASTEXITCODE`, and it is the exit
code when the script runs as a file: 0 good, 1 something is left to do, 3 vmlab cannot run on this
computer, 3010 Windows must restart first, as the MSI of Windows says it.

- **I1.** Each step looks at Windows and WSL and is done only when it is missing. So the same line
  goes on after a restart, a break or a fault. There is one file about the progress, `unfinished` of
  D6, because nothing in WSL says who made a distribution before the script can write into it. *Test
  (3):* kill after each step, then the same line.
- **I2.** First it finds the version and reads the `SHA256SUMS` of this release. When
  `vmlab-system-<version>.tar.gz` or `vmlab-windows-<version>-x86_64.exe` is not in it, it stops:
  "vmlab <version> cannot be installed on Windows with this script yet. Nothing was changed. In WSL
  you can install it with install.sh: ...". This list is not checked yet, and decides only whether
  to begin. Without `-Pre` and `-Version` it takes the newest full release. While that one is too
  old for Windows, or there is none, the text names the line with `-Pre`. *Test (3):* with
  v0.53.0-alpha nothing changes.
- **I3.** Then it checks, and changes nothing: the texts of section 9, 64-bit Windows 11, the
  processor, 15 GB of free room for the distribution, and the room for a copy (B1). The room is
  asked for when the user has no distribution, and again before one is made, because a run that uses
  an existing one does not need it. All that fails is shown together. *Test (3):* each check as a
  function with made-up facts.
- **I4.** Nested virtualization is known for certain only when WSL runs. Before, the script stops
  only for a sure reason: Windows before build 22000, a processor that is not x86_64, a policy, or
  virtualization off in the firmware. `VMMonitorModeExtensions` and `VirtualizationFirmwareEnabled`
  count only while no hypervisor runs, because with one Windows reports `False`. Windows tells the
  certain answer only to an administrator, and only when its feature is on. So the script looks for
  `/dev/kvm` in the distribution, before it installs anything in it. When it is missing (X5), the
  script removes the distribution again if it made it in this run, and ends. WSL itself stays. *Test
  (3):* the Windows VM of the test host is exactly this case.
- **I5.** WSL comes as the MSI of Microsoft, version 3.0.5 or later, with a pinned SHA-256 and a
  check that its signature is valid and from Microsoft. The `wsl.exe` that Windows brings is not
  used for it: on Windows 11 24H2 it ends with 1 when it has no console, and older ones do not know
  `--no-distribution`. An installed WSL of 2.7 or later stays as it is. For an older one the script
  asks whether to install the same pinned MSI over it, and names the distributions that run and
  would stop. It does not use `wsl --update`, which brings a version that is not pinned. Without a
  yes the text leaves the update to the user. 1618 of the MSI means that another installation runs:
  wait and try again, for 10 minutes. *Test (3):* a clean VM, and one with WSL.
- **I6.** Administrator rights are asked for once, for the MSI and `wsl.exe --install
  --no-distribution`, which turns on the Windows feature. All else runs as the user. The part with
  the rights copies the MSI into a new folder that only administrators can write, and checks its
  SHA-256 and its signature there, because a program of the user can change the first file. When the
  script itself runs as an administrator who is not the user at the screen, it stops, because WSL
  would belong to the wrong account. *Test (3):* a user without rights, with the password of an
  administrator.
- **I7.** When Windows must restart, the script says so, names the one line to run after it, and
  ends with exit code 3010. It never restarts Windows itself. *Test (3):* clean VM.
- **I8.** Each question has the answer no by default, and without a terminal no is the answer. Then
  there is no change of `.wslconfig`, no `wsl --shutdown` and no upgrade of a distribution of the
  user. `-Yes` answers only the one question about all that is new: WSL, the distribution and the
  command. The end is a list of what is left. *Test (3):*
  a run without a terminal.
- **I9.** It calls `install.sh` with `--no-fastpath` and prints one line: "The eBPF fast path does
  not run on WSL 2. vmlab uses its own network, which needs no rights." *Test (3):* the line, and
  exit code 0.
- **I10.** `.wslconfig` is read as WSL reads it: sections, `#`, and names without regard to case.
  Only `nestedVirtualization=false` below `[wsl2]` is a reason to change it. After a yes the script
  copies the file to `.wslconfig.vmlab-<date>`, changes this one line and keeps every other byte,
  with its encoding and line ends. It then needs `wsl --shutdown`, and asks again: this question
  names each distribution that runs. *Test (3):* files with comments, UTF-16, and the line in
  another section.
- **I11.** The end check opens `/dev/kvm` as the user and runs `vmlab doctor` through the new
  command. The last text says what was installed, where, where labs live (F6), and `vmlab --help` as
  the first command. A failed check gives exit code 1 and keeps what is there. *Test (3, 6).*

## 7. The distribution (Q8)

- **D1.** It is Ubuntu 24.04 LTS, the image of Canonical for WSL from `releases.ubuntu.com`, with
  its URL and SHA-256 written in the script. 24.04.5 has 371 MB, and its disk takes 1.4 GB after the
  first start. Canonical gives updates until 2029. A distribution of our own was not taken: vmlab
  would then owe security updates for a whole system. 26.04 is newer, but vmlab was tested in WSL
  with 24.04 only.
- **D2.** `wsl --install --from-file <image> --name vmlab --no-launch`, as the user. `--no-launch`
  leaves the questions of Ubuntu about a user out. When a distribution `vmlab` exists that the
  script did not make (D6), it stops and names `-Distribution`.
- **D3.** A root part then does, in this order: the packages that vmlab needs (`libpulse0` and
  `libpipewire-0.3-0t64`, without which vmlab-hv does not start, `libxkbcommon-x11-0`, without which
  the window of `vmlab console` ends at once, and the tools that `install.sh` lists, while the
  services of samba are masked, because vmlab starts `smbd` itself and they would only open ports),
  the user, `/etc/wsl.conf` with `systemd=true` and `default=<user>`, `loginctl enable-linger
  <user>`, and `install.sh --user <user>`. Then `wsl --terminate vmlab`, which stops only this one
  and brings systemd, the default user and the groups into use. Without lingering vmlab cannot start
  when systemd needs more than 10 s, as on a slow computer: WSL then starts no session for the user
  until the distribution starts again, and `/run/user/<uid>` is missing (seen in part 2). What apt
  and `install.sh` say goes to `/var/log/vmlab-windows.log`, because `install.sh` tells the user to
  restart the computer for the new group. Its warnings and errors stay on the screen. *Test
  (3):* clean VM.
- **D4.** The user has the name of the Windows user in small letters, with only the letters that
  Linux allows, and `vmlab` when nothing is left or when Ubuntu has the name for itself, as
  `backup`. It is in the groups of G3 of the machine install. It has no password and may use `sudo`
  without one. WSL gives root to the Windows user anyway (`wsl -u root`), so a password would
  protect nothing.
- **D5.** Canonical gives the security updates, and `unattended-upgrades`, which is on in the image,
  installs them. It works only while the distribution runs, so `vmlab doctor` on WSL says when the
  last update is more than 30 days old, with the command. It takes the newer one of
  `/var/lib/apt/periodic/unattended-upgrades-stamp` and `/var/lib/dpkg/status`. WSL itself and its
  kernel get updates from Microsoft. *Test (3).*
- **D6.** The script writes `/etc/vmlab-windows` in a distribution that it made, with the id of it,
  before anything else in there. Removal (R2) needs this file and the same id in Windows. Before WSL
  makes the distribution, the script writes its folder, `%LOCALAPPDATA%\wsl\vmlab-<random id>`, to
  the file `unfinished` (section 2), and gives it to WSL with `--location`. So after a break between
  the two the distribution in this folder is its own, and the next run goes on with it. One whose
  import did not end is removed and made again. The file goes away when the distribution is
  finished. **The name `vmlab` alone never makes a distribution its own.** *Test (3):* a break
  between the import and the mark, a break in the import, and a foreign distribution with the name
  `vmlab`.
- **D7.** `-Distribution <name>` uses an existing one. It must be WSL 2 on x86_64 with systemd on
  and a default user that is not root. When one of these is missing, the script names it with the
  lines to change, and changes nothing. There the script installs no package: it prints the command.
  When its user is new in the group `vmlab`, it must start again, and the script asks before it
  stops it. Without a yes this is in the list of what is left.
- **D8.** Without the option the script looks in each WSL 2 distribution of the user for a vmlab, at
  `/usr/local/bin/vmlab` and `~/.local/bin/vmlab`. It starts them for this, and leaves out the ones
  of Docker and Podman. When it finds one, it offers the upgrade there first, and a new distribution
  second.

## 8. Trust (Q9)

- **T1.** `install.ps1` and `install.sh` come from vmlab.io over HTTPS, as `install.sh` does today.
  That is the root of the chain. The key of the releases is in `install.sh`. `install.ps1` has no
  key and checks no release, so there is one place for it.
- **T2.** In `install.ps1` are pinned with SHA-256: the MSI of WSL, the image of Ubuntu and cosign.
  A file that does not match is deleted, and the script stops.
- **T3.** `install.sh` needs cosign v2.6.1, and no fresh distribution has it. The root part
  downloads it with the version, URL and SHA-256 of `scripts/install-cosign.sh` to
  `/usr/local/lib/vmlab-setup/`, owned by root (I2 of the machine install), and puts this folder in
  the `PATH` of `install.sh` only. It has 148 MB, and stays for the next update. In an existing
  distribution it is the same, beside a cosign that the user may have. The script never uses
  `--insecure-skip-signature`. It only names it in the way back of B4. *Test (3):* the pins in both files are equal (`just ci::check`).
- **T4.** The command is a file of the release, `vmlab-windows-<version>-x86_64.exe`, in the signed
  `SHA256SUMS`. `install.sh --version <version> --fetch` downloads and checks it into a new folder
  that only root can write. Windows copies it from `\\wsl.localhost\...`, compares its SHA-256 with
  the one that `sha256sum` gives in WSL, and then renames it into place. *Test (3):* a changed file
  is refused.
- **T5.** The version is decided once, on Windows, and each later step gets it with `--version`.

The distribution can change what the command does, and a program of the Windows user can change
both. That is no new way in: both already act for this user.

## 9. When it cannot work (Q10, Q11)

Each text says what was found, that nothing was changed (or what was), and who can change it. None
says how to get around a policy. The script ends with exit code 3.

| | Found | Text |
|---|---|---|
| X1 | Windows before build 22000 | "vmlab needs Windows 11. WSL on Windows 10 has no nested virtualization, so no machine of vmlab can start there." |
| X2 | `PROCESSOR_ARCHITECTURE` of the computer in the registry is ARM64, or `Win32_Processor` says Arm. The variable of the process says AMD64 in an x64 PowerShell on Arm | "vmlab runs only on x86_64 processors. This computer has an Arm processor." |
| X3 | PowerShell is in `ConstrainedLanguage` | "A policy of this computer limits PowerShell, and this script cannot run. Ask your administrator. What it needs: WSL 2, and the program vmlab.exe in your profile." |
| X4 | `AllowWSL` = 0 in `HKLM\Software\Policies\WSL`, or WSL says `ERROR_ACCESS_DISABLED_BY_POLICY` | "WSL is turned off on this computer by a policy. Ask your administrator to allow it." |
| X5 | No `/dev/kvm` in WSL | See below |
| X6 | Windows does not start `vmlab.exe` | See below |
| X7 | No administrator rights, or the question for them was refused | "WSL is not installed, and only an administrator can install it. An administrator can run: ..." with the two commands. The same line goes on after that |
| X8 | A download is blocked. Without an answer of the other side the script tries three times, because PowerShell 5.1 loses a connection at times | The address, the error, and that a proxy or a firewall can be the reason |

- **X5** has five reasons, in this order: `nestedVirtualization=false` in `.wslconfig` (then I10,
  because WSL gives no warning for it), a `.wslconfig` that was changed after WSL started, which the
  uptime of WSL says (then the text names the `wsl --shutdown` that is still to do, with exit code 1,
  and what was made stays for the next run), the policy `AllowNestedVirtualization`, virtualization off
  in the firmware, and else: "This processor, or the virtual machine that this Windows runs in,
  gives WSL no nested virtualization. vmlab cannot run x86 machines or containers here." WSL itself
  writes "Nested virtualization is not supported on this machine" in the last case.
- **X6.** The `.exe` has no signature of a certificate. SmartScreen looks at files with the mark
  that they came from the internet, and this one has no mark (T4). Smart App Control, when it is on,
  blocks it all the same. So the script starts the new command once. When Windows refuses, it says:
  "Windows does not start vmlab.exe, because it has no signature (Smart App Control, or a policy of
  this computer). vmlab itself is installed. Use it like this: `wsl -d vmlab --exec vmlab <words>`",
  and ends with exit code 1. It names no way to turn the protection off, and it puts no `.cmd` file
  there in its place, because that changes words and runs what follows an `&`, and would get around
  a policy for programs. Paths and the current folder are not translated in that line. The first
  version is built without a signature. A certificate can be added later: the build then signs the
  file before the checksums are made, and only this rule changes. *Test (3):* Smart App Control on.

## 10. Update, way back, removal (Q7, Q14)

- **U1.** The same line updates. It uses the distribution that the command names, without a question
  about which one and without a copy (B1). That one also comes before a distribution that an earlier
  run began and did not finish. *Test (4).*
- **U2.** vmlab comes first, by `install.sh` and its rules for running labs, and then the command.
  So a break leaves a new vmlab with an old command. That works, because vmlab understands each
  number of the contract (C6) that was ever released. *Test (4):* a break between both.
- **U3.** An older vmlab than the command, as after a change by hand, ignores `VMLAB_WINDOWS` and
  runs in `/`. There it finds no lab, says so and ends with 1. A vmlab that does not know the number
  stops: "Update vmlab: run the line of the installer again". The command has no version of its own
  but this number, and nothing else can make the two not fit. So `vmlab doctor` shows no version of
  the command. *Test (4).*
- **U4.** Windows does not let a program that runs be overwritten, but it can be renamed. So the
  script renames the old one to `vmlab.exe.old`, puts the new one in place, and deletes the old one
  at the next run. When that one still runs at the next update, the name is `vmlab.exe.old2`. *Test
  (4):* an update while `vmlab shell` is open.
- **U5.** `install.sh` has no terminal here, so its last step, `vmlab account upgrade`, asks nothing
  and changes nothing. The script runs it again after that, at the terminal of the user, as
  `install.sh` starts it: as the user, with the groups of now. It asks for each lab by name before it
  stops it (V2 of the machine install), about the templates and about the old programs. What is not
  done is in the list of what is left, with exit code 1: an older vmlab in the home, and the labs
  that an older vmlab still runs. *Test (4):* a running lab, with yes, with no, and without a
  terminal.
- **B1.** Before the script upgrades a vmlab that was in a distribution of the user, it offers a
  copy. It does not at a later update and not when it puts vmlab into a distribution that had none:
  there `install.sh --uninstall` is the way back. A vmlab before 0.51.0 is refused before the copy,
  with the steps of section 10 of the machine install. The copy is made with `wsl --export
  <name> <file>.tar`. The question says that this stops the distribution with everything in it, that
  nothing in it can be used until the copy is done, how large its disk is, how much room is free (as
  much as the disk is asked for), and about how long it takes: 1 minute for 1.5 GB. Without room it
  offers another drive. It does not go on without a yes to "upgrade without a copy". The `.vhdx`
  form is twice as fast and was not taken: it fails until **all** distributions have stopped. *Test
  (4).*
- **B2.** It makes the copy only when no machine of vmlab runs there, as V2 of the machine install:
  it asks for each lab by name, and one no means no copy, and then the question of B1. The copy is
  taken before the first change. It has the name `<name>-before-vmlab-<version>-<time>.tar`, and
  `.part` behind it until it is whole. An export that fails leaves no file, and the script stops.
  After a break the next run offers the copy that is there before it offers a new one. It looks for
  it only in the profile of the user, and not on another drive.
- **B3.** The way back: `wsl --import <name>-before <folder> <file>.tar` brings the copy back under
  a new name, beside the upgraded one, and no other distribution stops for it. The user looks at it,
  and only then removes the other one and sets the default with `wsl --set-default`. The default
  user comes from `default=` in `/etc/wsl.conf`. Without that line it is root, and `wsl --manage
  <name>-before --set-default-user <user>` repairs it. The command on Windows still names the
  upgraded distribution after that. It cannot be turned to the other one: a vmlab before 0.54.0 is in
  the home, where the command does not look, and does not know the folder that it hands over. So the
  lines remove the command with `-Uninstall`, and the older vmlab is used in a window of WSL. The
  script prints these lines with the real names at the end of an upgrade and writes them into
  `<file>.txt`, right after the copy. *Test (4):* from both versions, with the lines as they are.
- **B4.** Without a copy the way back is the one of `install.sh`: the old version with `--version`,
  and the links of V3 of the machine install keep the templates in use. For a version before 0.53.0
  the line has `--insecure-skip-signature`, because `install.sh` stops without a key signature, and
  the text says so. The question before it says that the copy is the safe way.
- **B5.** The old `.wslconfig` is in the copy of I10. The text names it, with the `wsl --shutdown`
  that its return needs.
- **R1.** `-Uninstall` removes the command, its folder and its entry in `PATH`, without a question,
  because the line of the installer brings them back. They go also when a distribution stays, and
  when one is there that is not finished. It needs no connection. It does not stop a lab.
  A command that runs cannot be deleted. It gets the name of U4, and the last text names the folder.
- **R2.** The one question is about the distribution, only when D6 says that the script made it, or
  when an earlier run began it. When the command names another one, both are handled in one run. It
  lists the labs and templates in it, with their sizes, and the labs that run, and wants the name of
  the distribution typed. Then `wsl --unregister`, which deletes its disk. Without the name, and
  without a terminal, it stays, and a later `-Uninstall` finds it by its folder and its mark. In
  another distribution it prints the line for `install.sh --uninstall` and does nothing. One that
  does not start cannot show its mark, so it stays too. *Test (4):* an own and a foreign one.
- **R3.** WSL, the Windows feature, `.wslconfig` and its copies stay, and the last text names them.

## 11. What was tried

All of it was tried in virtual machines of a vmlab lab on a Linux host with an AMD processor, with
`nested = true`: Windows 11 Enterprise 24H2 (26100.1742) and Windows 10 22H2 (19045.2006). WSL was
3.0.5 with its kernel 6.18, vmlab 0.53.0-alpha, laid out by hand as the machine install does it. The
command was a prototype in C of 19 KB. "From the source" means the published source of WSL 3.0.5.

| | Tried | Result |
|---|---|---|
| Q1 | A user unit with lingering, nothing of Windows open | The distribution stops after 16 s |
| Q1 | The same unit, holding through `/init ... wslg.exe` | It stays for the 45 s of the work and stops 14 s later. `wslg.exe` is gone |
| Q1 | A lab with a machine, a stand-in for the supervisor that holds, all windows closed | 10 minutes later the distribution and the machine run, with no `wsl.exe` and one `wslg.exe` |
| Q1 | `vmlab down` after that | 19 s later the distribution stops, also after a console was open. With the socket of the shell in `WSL_INTEROP` instead of `/run/WSL/1_interop` it never stops, because `/init` stays |
| Q1 | The socket of the distribution, after the Windows logon that started WSL has ended | "Invalid argument". The socket of the shell works |
| Q1 | The variables in a systemd unit | No `WSL_DISTRO_NAME`. `wslpath -w /` gives `\\wsl.localhost\vmlab\`, and `/init` starts a Windows program |
| Q2 | 36 words through the `.exe` | cmd: all right. PowerShell 7.7.1: all but `~`, which the shell itself expands. PowerShell 5.1: 6 wrong (C3) |
| Q2 | The same through a `.cmd` file | 12 wrong from both PowerShells. `%` and `^` change, and the text after `&` or the pipe sign runs as a command |
| Q2 | Exit codes 0, 1, 2, 42, 127, 255 and 3 MB of random bytes through a pipe | The same on the other side |
| Q2 | A pseudo-console and a console window | 101x31, and 132x40 after a resize, arrive. `xterm-256color`, colours pass. Ctrl-C is SIGINT in the program, and its exit code 42 comes back. A closed terminal is SIGHUP |
| Q2 | Time to start | 160 to 500 ms, as `wsl.exe` alone |
| Q3 | `C:\`, a folder with spaces and `ü`, `\\wsl.localhost\<name>\home\...` | Right, also through the variable of C6 |
| Q3 | `wsl --cd` with a `subst` drive, and with the `Z:` that `pushd` makes | "Failed to translate", then the command runs in the home |
| Q3 | `wslpath -u` with the same folders | Exit code 1. Right for `C:\`, `C:/`, `\\?\C:\`, `\\wsl.localhost\` and `\\wsl$\` |
| Q4 | Nothing new | The numbers are from [s1-wsl.md](../server-mode/s1-wsl.md) |
| Q5 | `vmlab console` from cmd in the session of the user | Exit code 0. The window is on the Windows desktop, also after the cmd window was closed |
| Q5 | The same in the image without `libxkbcommon-x11-0` (part 2) | `vmlab console` ends with 0, but the viewer ends at once. `viewer.log` names the library. With the package the window stands |
| Q8 | systemd needs more than 10 s, `vmlab daemon start` (part 2) | Without lingering: no `/run/user/<uid>`, exit code 1, 2 of 2. With lingering: vmlab starts, 2 of 2 |
| Q5 | A forwarded port of the lab, from a Windows program | `127.0.0.1` reaches the SSH server of the machine |
| Q6 | Nothing new | vmlab says `network fast path: userspace`, and the lab works |
| Q7 | A new `.exe` over one that runs | To overwrite it fails. To rename it and put the new one there works, and both give the right exit code |
| Q7 | A vmlab without the variable of C6, in `/` | `up`, `status` and `destroy`: "no vmlab.wcl found", exit code 1 |
| Q8 | Ubuntu 24.04.5, 388,975,696 bytes, `wsl --install --from-file --no-launch` as a normal user | 70 s, a disk of 1.4 GB, systemd on, no user yet. After D3 the user has the groups, and systemd is `running` |
| Q8 | vmlab-hv in the fresh image | It ends with 127 without the two libraries of D3 |
| Q8 | Security updates | `unattended-upgrades` and its timers are on, for the security updates of Ubuntu |
| Q9 | `install.sh --fetch` with cosign 2.6.1 in WSL | "Verified OK" and the file in 4 s. A file that is not in the release: exit code 1 |
| Q9 | A file copied from `\\wsl.localhost\...` | The same SHA-256, and no mark that it came from the internet |
| Q10 | Windows 10 with the package of WSL and both features on | It refuses every distribution, because a part of Windows from November 2022 is missing. From the source: nested virtualization is off below build 22000. So no `/dev/kvm` in any case |
| Q10 | Arm | Not tried: no such computer. From the source: nested virtualization is off. `install.sh` has no build for it |
| Q11 | `nestedVirtualization=false` in `.wslconfig` | No `/dev/kvm`, and no warning of WSL |
| Q11 | `AllowWSL` = 0 | Each call ends with -1: "This program is blocked by group policy" and `ERROR_ACCESS_DISABLED_BY_POLICY`. Only `--version` works |
| Q11 | Smart App Control on, then an `.exe` without a signature | It does not start, with and without the mark of the internet: "An Application Control policy has blocked this file". From cmd the exit code is 9020. A `.cmd` file runs, and PowerShell stays in `FullLanguage`. SmartScreen itself was not tried: what X6 says of it is from the documentation of Microsoft |
| Q12 | An x86 machine in WSL in the Windows 11 VM, with the Hyper-V features of vmlab on and off | Not possible. WSL says "Nested virtualization is not supported on this machine", and there is no `/dev/kvm` |
| Q12 | An aarch64 VM there, which vmlab-hv emulates without KVM | It runs. First `up` 3 min 20 s, later 28 s |
| Q13 | `install.sh --fetch` of a file that v0.53.0-alpha does not have | "Verified OK" for the list, then exit code 1. The list alone tells it before anything changes (I2) |
| Q14 | `wsl --export` to a tar, with a disk of 2.7 GB | 102 s, 2.9 GB. The distribution stops, and each use of it fails until the end |
| Q14 | `wsl --import` of it under a new name | 97 s. All 45,550 files, owners, rights, `setuid` and capabilities, and the default user from `/etc/wsl.conf` |
| Q14 | The same as a `.vhdx` | It fails with a sharing violation until the machine of WSL has stopped, which is about 60 s after the last distribution. Then 43 s, and 40 s back. So the tar was taken |
| Q14 | No `default=` in `/etc/wsl.conf` | The copy comes back with root as its user. `wsl --manage <name> --set-default-user <user>` repairs it |

Turning WSL on (W2, I5 to I7):

| Tried | Result |
|---|---|
| `wsl --install --no-distribution` of Windows itself | Windows 11: without a console exit code 1, with one it installs. Windows 10: the option is not known |
| The MSI of Microsoft, 367,788,032 bytes | Signature valid, Microsoft Corporation. 80 s. 1618 while another installation ran |
| Then `wsl --install --no-distribution` | The feature is on after 60 to 106 s. Windows wants a restart |
| A distribution before this restart | `HCS_E_SERVICE_NOT_AVAILABLE`, and it is not known yet if nested virtualization works |
| The question for nested virtualization to Windows | As administrator: an answer. As a normal user: access denied |
| The facts of the processor with WSL on | `VMMonitorModeExtensions` is `False` though WSL runs |

The script itself (part 3), in the same Windows 11 VM, with a user without rights and the password of an
administrator. The release was one of our own with its own key. Because the VM has no `/dev/kvm`, a
copy of the script went on without it. `scripts/windows_install_copy.py` makes this copy, and
another one that ends after a named step. The script that users get has neither.

| | Tried | Result |
|---|---|---|
| I6, I7 | A clean Windows, the question of Windows for rights refused, then accepted | The text of X7 with exit code 3. Then WSL is installed, and 3010. The same line before the restart says so again |
| I5 | WSL 2.6.3 | Without a terminal nothing changes. After a yes 3.0.5 is installed over it and the script goes on |
| I4, X5 | The line after the restart, without the copy for tests | The distribution is made, `/dev/kvm` is missing, the distribution and its folder are gone again. Exit code 3 |
| I11 | The same with the copy | 7 minutes. `vmlab doctor` through the command names only nested virtualization and `/dev/kvm`. `wsl -d vmlab` asks for no user. Nothing listens beyond the distribution |
| I1, D6 | The script killed in the middle of the import | WSL removes what it began. The next run makes it again |
| I1, D6 | The script killed after each of ten steps, the same line after each | Each run goes on with the same distribution, also after the import and before the mark |
| D8 | A distribution of the user beside all of this | The same registry entry, still the default, the same content. WSL itself writes `hosts`, `hostname`, `resolv.conf` and `ld.so.cache` at each start |
| D7 | `-Distribution` with root as the user and no systemd, and with a good one | Both are named, exit code 3. In the good one no package, no `wsl.conf` and no `sudoers` changes |
| I10 | `nestedVirtualization=false` in a file in UTF-16 | One value changes, the copy is there, `wsl --shutdown` is a question of its own. Without a terminal nothing changes |
| X3, X4, X5 | `ConstrainedLanguage`, `AllowWSL` = 0, `AllowNestedVirtualization` = 0 | Each its text, exit code 3 |
| I6 | The system account, and another administrator on the desktop of the user | Refused, exit code 3 |
| I4 | A logon without a desktop, as over SSH | Windows denies each question to WMI. So no answer counts as unknown, and the services of Windows decide whether WSL is on |
| D6 | A distribution `vmlab` that the script did not make, also with the mark of another one | "This script did not make it", exit code 1, nothing written |
| D8 | A `vmlab` in a distribution of the user | The upgrade there is offered first. Twice no changes nothing |
| T2, T4 | An image with another SHA-256, and a command that changed on its way to Windows | Deleted, exit code 1 |
| X6 | Smart App Control on | vmlab is installed, `vmlab.exe` does not start, the text is right, exit code 1. The line that it names works |
| X2 | Arm | Not tried: no such computer |

The update, the upgrade and the removal (part 4), in a VM of the same kind and with the same copies of
the script. Two distributions of the user had v0.51.0-alpha and v0.53.0-alpha, each with an aarch64
lab and a snapshot of it. "The lab works" means: it starts with its state, takes a change, and the
snapshot from the old vmlab brings the old state back.

| | Tried | Result |
|---|---|---|
| U2 | The plain line and `-Distribution`, both without a terminal | Exit code 1. The SHA-256 of 9,288 files and links in the distribution is the same before and after |
| U2, B1 | From v0.53.0-alpha with its lab running, yes to each question | The copy of 2.7 GB is made, the lab is stopped after its question, the templates move to the shared store and the old programs are gone. The lab works |
| U2, B1 | From v0.51.0-alpha, with a yes to `.wslconfig` and to `wsl --shutdown` too | The question names the distributions that run. Then the same as above, and the lab works |
| B3, B5 | The printed way back to v0.51.0-alpha | The old vmlab and the lab work in the copy. The lines name the copy of `.wslconfig` |
| B4 | No copy: from v0.54.0-alpha, and from v0.51.0-alpha in the home | `install.sh --version` brings the older one back in place. For v0.51.0-alpha `--uninstall` comes first, its question about the templates gets a no, and the links to them stay |
| B1 | A break after the copy, then the same line | The next run offers the copy that is there |
| B3 | The printed way back to v0.53.0-alpha, each line as it stands | `wsl --import` makes only the last folder of its path, so the lines make the folder first. The copy has the default user, the old vmlab, the files and the lab, and the lab works |
| R1, R2 | `-Uninstall` after an upgrade in a distribution of the user | The command and its entry in `PATH` are gone, and the running lab goes on. The text names the line that removes vmlab in the distribution |
| U1, U5 | From one release to the next, with a lab that runs | vmlab comes first. No: the lab goes on, exit code 1, and the text names the lab and the command that is left. Yes: nothing is left, and the lab and its snapshot work. Also in PowerShell 7.7.1 |
| U4 | The same while a `vmlab.exe` runs | It gets the name `vmlab.exe.old`, and at the next update the name `vmlab.exe.old2`. Both are gone at the next run after its end |
| U2 | An update that is killed at five places: in `install.sh`, after it, after `vmlab account upgrade`, before the command and after it | Each time the old command runs the new vmlab, and the same line goes to the end in 40 to 77 s |
| R2 | `-Uninstall` for the own distribution: without a terminal, and with its name in capitals | The distribution stays |
| R2 | The script killed after the command is gone | The distribution is whole. The next `-Uninstall` finds it |
| U1, R1, R2 | A first install killed after the import, then the command of another distribution | The plain line takes the one of the command. `-Uninstall` without a terminal removes the command and its entry in `PATH`, and both distributions stay. With the name typed only the unfinished one goes |
| R2 | The name typed | The labs and templates were listed with their sizes, and the lab that ran. The distribution and its folder are gone, and the ones of the user are as before |
| R1 | `-Uninstall` with nothing installed | Exit code 1, and nothing changes |
| X5, I10 | Yes to the change of `.wslconfig`, no to `wsl --shutdown`, then the same line | It stops before it changes the distribution, and names the shutdown that is still to do |

The 36 words of C2, each followed by the word `last`:

```text
plain            two words        (empty)          a"b              "quoted"
back\slash       end\             end space\       C:\Users\me\my lab\
$HOME            $(id)            `id`             a;b              a|b
a&b              a>b              *                ?                ~
%PATH%           !x!              ^                ^^               ü
日本語           😀               it's             tab<tab>x        --
-d               --exec           (x)              #c               \\srv\share
a\"b             a\\"b
```

`end space\` has a space after the `\`. The six that PowerShell 5.1 damages: the empty word, `a"b`,
`"quoted"`, `C:\Users\me\my lab\`, `a\"b` and `a\\"b`.

What is left for a real computer: `/dev/kvm` in WSL, an x86 VM and a container through the command,
`vmlab doctor` without a fault, a real network drive, and a computer with the policies of a company.
