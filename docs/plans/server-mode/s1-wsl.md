# Server mode S1: a client in WSL, measured

The tables 1, 2 and 8 of the FUSE test ([t1-fuse.md](t1-fuse.md)) with a client in WSL,
over the real connection, and what the proof of S1 showed there. The same for a client
that is Linux is in [s1-files.md](s1-files.md).

## Verdict

- **A lab in the file system of WSL works well.** A list and `git status` that were asked
  before are fast, and a change on the client is seen on the server at once.
- **A lab on the Windows drive works, and is slow.** It took 20 to 80 ms to read one small
  file, and 29 s for `git status` in a repo of only 2,000 files. Programs in WSL are slow
  there too, at 17 ms for each file and 8 s.
- The files of a lab belong in the file system of WSL. The manual says so.

## How it was measured

The client was a Windows 11 machine (24H2) of vmlab with 8 processors, 10 GiB and nested
virtualization, with WSL 3.0.5 (NAT mode) and Ubuntu 24.04. The server was a container on
the same computer.

- The connection from WSL had a round trip of 1.4 ms and carried 31 to 40 MB/s in each
  direction with plain TCP, because WSL ran in a virtual machine inside of a virtual
  machine. So the values for large files say how much of this connection is used, and
  nothing about 1 Gbit/s.
- "WSL" is a folder in the home of the user in WSL. "Windows drive" is a folder below
  `/mnt/c`. "Local" is the same program in the same folder, run in WSL.
- The caches were not dropped. "First" means that the server had not seen these files: the
  client made them.
- Other work ran on the computer and on its disk, so small differences mean nothing. Each
  value is from one round.
- 16 threads were slow in WSL itself, also without a server, because its processors were
  virtual two times. A computer of its own will do better there.

## One large file

| | WSL, local | WSL, mount | Windows drive, local | Windows drive, mount |
|---|---|---|---|---|
| Write in order, MB/s | 60 | 21 | 16 | 22 |
| Read in order, MB/s | 1301 | 34 | 38 | 26 |
| Write in order, 4 KiB calls, MB/s | 80 | 6 | 1 | 1 |
| Random reads of 4 KiB, 1 thread, per s | 1,000 | 380 | 820 | 240 |
| Random reads of 4 KiB, 32 threads, per s | 2,130 | 1,610 | 2,470 | 1,260 |
| Random writes of 4 KiB, 1 thread, per s | 720 | 370 | under 1 | 130 |

## Many small files

The time for each file of 9 KiB, in milliseconds, in folders of 20 files. In WSL there were
20,000 files, and 2,000 on the Windows drive. There the server wrote and removed only 400.

| | WSL, local | WSL, mount | Windows drive, local | Windows drive, mount |
|---|---|---|---|---|
| Write | 0.25 | 6.1 | 34 | 54 |
| First list with attributes | 0.003 | 0.29 | 4.4 | 7.2 |
| List again | 0.003 | 0.005 | 4.3 | 7.4 |
| First read | 0.01 | 2.1 | 18 | 37 |
| Read again | 0.01 | 2.1 | 17 | 62 |
| Remove | 0.02 | 3.0 | 22 | 370 |
| Write, 16 threads | 5.2 | 2.3 | 10 | 18 |
| First list, 16 threads | 0.82 | 0.04 | 2.3 | 2.5 |
| First read, 16 threads | 2.6 | 2.3 | 7.2 | 27 |
| Remove, 16 threads | 0.87 | 1.8 | 3.1 | 19 |

- In WSL the mount costs one to five round trips for each file, as in the FUSE test.
- "Read again" asks the client for most files, because the tree is larger than the 32 MiB
  that the mount holds (see [s1-files.md](s1-files.md)).
- The Windows drive reports no changes. So the server keeps what it knows for one second
  only and asks for each file again (F16). Windows takes milliseconds for each of these
  questions, and one file needs more than one.

`git status` in a repo of 20,000 files in WSL, and of 2,000 files on the Windows drive, in
milliseconds:

| | WSL, local | WSL, mount | Windows drive, local | Windows drive, mount |
|---|---|---|---|---|
| First | 41 | 72,300 | 8,650 | 155,000 |
| Again at once | 38 | 153 | 10,170 | 29,500 |
| Again after 2 s | 36 | 91 | 8,330 | 31,500 |

The first `git status` on the server reads each file. The repo was made on the client, and
the server shows other numbers for the owner and the file system, so what git has written
down of each file does not fit. git keeps the new numbers, and the next one is fast. The
two sides would do this to each other in turn, so use git on the client.

## When a change on the client is seen on the server

The longest of 12 tries, in seconds:

| Change on the client | WSL | Windows drive |
|---|---|---|
| Content of the same length | 0.16 | 0.11 |
| File got longer | 0.12 | 0.07 |
| File replaced by a rename | 0.74 | 0.10 |
| New file, looked for before | 0.01 | 0.73 |
| New file in a list | 0.01 | 0.91 |
| Removed file | 0.01 | 0.59 |
| Content through a file that stays open | 0.01 | 0.61 |

The values of WSL are from two rounds, and the longer one counts. In an earlier round, beside
other work on the same disk, one try with a longer file took 2.1 s. The Windows drive
reports nothing, so its changes are seen when the second of the cache is over.

## The proof of S1 with this client

A lab with a Debian 13 and a Windows Server 2025 machine, from a folder of WSL. The lab file
and the image in the CD drive of the Linux machine stayed in WSL.

| What | Result |
|---|---|
| `up`, with a cut of 8 s in it | the command ended and said that `up` goes on. Both machines were ready later, also the one with the CD drive |
| `status`, `exec`, `shell`, `logs` | right on both machines. `exec` took 0.06 s |
| The disc in the guest | the same SHA-256 as the file in WSL |
| `snapshot create` and `restore` of the running lab | both machines were back at the old state |
| `console` of both machines | the picture came in WSL, and a program of Windows reached the same port on `127.0.0.1`. The server opened no port |
| A cut during `exec` | the command ended and said that its program may go on, and the program did |
| A cut of 30 s while the lab only ran | the client came back by itself, the disc was read again, and no machine had started again |
| The terminal that started the client program was closed before the cuts | the client program went on (WS8 of [t3-wsl.md](t3-wsl.md)) |
| Windows switched off, and a second client on Linux | the second client saw the lab under the name of the first, used `exec`, `logs` and `console`, and stopped a machine. A start was refused, because the lab file was out of reach |
| Windows on again | the first client saw the stopped machine, started it, and its disc worked |
| `down` and `destroy` | nothing of the lab was left on the server, and the client program ended |

The connection was cut by ending the port service on the server. Sleep of Windows was not
tested, for the reason in [t3-wsl.md](t3-wsl.md).
