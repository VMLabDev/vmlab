# Server mode T1: a FUSE mount of a client folder

In server mode a program on the client serves a folder, and the daemon on the
server mounts it with FUSE, without root rights. The daemon, the machines and
Samba then open normal paths. This document says if that holds, how fast it is,
and what the design must respect. A prototype was built for it and thrown away.

Codes: `D` rule for the design, `L` limit.

## Verdict

**It works with these limits.** Labs, shared folders, ISO files and Samba work on
the mount. The tests of sections 3 to 7 ran with the last version of the prototype.
The mount gave no wrong data in them, and no process waited without an end. Earlier
versions did give wrong data in another test (see "How it was tested"). Large files
use the full speed of the connection.

- L1: Work on many small files, one after the other, misses the goal of "at most
  5 times slower than locally". Each new, changed or removed file costs one to
  three round trips, and a local call costs a few microseconds. Listing again,
  reading again and `git status` again do reach the goal, but only when the client
  reports changes to the server (D1).
- L2: `inotify` on the mount does not report a change that is made on the client
  (D2).
- L3: Only the account that made the mount can reach it. Root cannot, and a
  container that Docker starts cannot (D9).
- L4: While the connection is down, each program that touches the mount waits,
  up to a limit that the design must set (D6).

| Goal | Result | |
|---|---|---|
| No wrong data from the mount, no process that hangs (sections 3 to 7) | none, all five sections run with the last version | met |
| Large files: at least 70 % of the connection | 100 % at 1 Gbit/s | met |
| Small files at most 5 times slower than locally | 1.3 to 4 times for what is known already, 32 to 390 times for the rest | missed, see L1 |
| Changes seen after about one second | at most 1.0 s, with change messages about 3 ms | met |

## How it was tested

The prototype is one Rust program with three parts: a file server for one folder,
a FUSE mount, and a switch between them. All traffic is one TCP connection. It was
not encrypted, so the cost of encryption is not in the numbers.

- "1 Gbit/s" is the switch with a limit of 1 Gbit/s and 0.25 ms of delay in each
  direction. Plain TCP through it reached 117 MB/s with a round trip of 0.53 ms.
  Values a little above that are the tolerance of the switch.
- "No limit" is the same two programs over the loopback device, without the switch.
- Client and server ran on one computer with 32 threads and Linux 7.3. Other work
  ran there at the same time, so small differences mean nothing.
- Tables 1 and 2 use a folder in memory (tmpfs) on both sides. Its disk was slower
  than the connection. The guest tests use a btrfs folder on an encrypted disk.
- Correctness: a test makes random calls (write, append, truncate, rename, link,
  mmap, holes, open files that lose their name, and others) on the mount and on a
  local folder and compares each result, and at the end the trees on the mount, on
  the client and in the local folder. The last version passed 32 of 32 runs, with
  round trips from none to 2 ms.
- Versions: sections 2 to 8 are from the last version, except where they name an
  earlier one. Table 1 is from earlier versions. Its large file, in order and behind,
  was repeated with the last one: 119 MB/s written and 121 MB/s read at 1 Gbit/s, 2557
  and 3950 MB/s without a limit.
- The last version was built a second time from the same source for sections 3 to 6,
  and passed 16 more runs of the test with random calls.
- Sections 3 to 5 compare the mount with a local folder, through the same devices of
  the same guests. They say what the mount changes, and nothing about the devices.

Earlier versions had these faults. The test with random calls and the test of section
8 found them on the server itself, without a guest, and each is a rule for the design:

| Fault of an earlier version | Rule |
|---|---|
| Appended data and pages of an `mmap` went to the wrong place | D8 |
| A file with several hard links lost its path | D11 |
| A late answer put an older state of a file back | D10 |
| A folder that the client could not read was listed as empty | the server must report the error |
| A list stayed old after a change on the client | D1 |
| `open` of a file that was just replaced ended in `ESTALE` | D1 |

Three ways to write were compared:

- **through**: a `write` waits for the client.
- **behind**: the mount program reports a `write` as done at once and holds up to
  16 MiB on the way. `close`, `fsync`, `stat` and a read of the same place wait
  for it, and `close` and `fsync` report its errors.
- **kernel**: the write-back cache of the FUSE kernel code.

## 1. One large file (4 GiB)

| | local | no limit, behind | no limit, through | 1 Gbit/s, behind | 1 Gbit/s, through |
|---|---|---|---|---|---|
| Write in order, MB/s | 6892 | 3326 | 1102 | 118 | 100 |
| Read in order, MB/s | 13199 | 4491 | 2965 | 121 | 121 |
| Write in order, 4 KiB calls, MB/s | 5831 | 476 | 126 | 118 | 7 |
| Random reads of 4 KiB, 1 thread, per s | 556,000 | 39,400 | 31,100 | 1,520 | 1,710 |
| Random reads of 4 KiB, 32 threads, per s | 6,400,000 | 219,000 | 197,000 | 30,000 | 30,100 |
| Random writes of 4 KiB, 1 thread, per s | 511,000 | 99,900 | 36,700 | 28,000 | 1,710 |

The kernel's own write-back is as fast as "behind" (120 MB/s written at 1 Gbit/s),
but it is no choice: see section 8. A read-ahead in the mount program gave nothing
at this round trip: without it the read was as fast (122 MB/s).

## 2. Many small files

A tree of 20,000 files in 1,000 folders, about 9 KiB for each file, at 1 Gbit/s
and 0.5 ms. Times in seconds. "Cache 1 s" asks the client again after one second.
"Change messages" means that the client watches its folder and tells the server what
changed, so the server may keep what it knows (D1).

| | local | cache 1 s | change messages | cache 1 s, 16 threads | local, 16 threads |
|---|---|---|---|---|---|
| Write | 0.11 | 49.1 | 42.8 | 4.1 | 0.02 |
| List with attributes | 0.02 | 0.71 | 0.71 | 0.70 | 0.02 |
| List again | 0.02 | 0.69 | 0.03 | 0.67 | 0.02 |
| Read | 0.08 | 36.1 | 2.6 | 2.8 | 0.01 |
| Read again | 0.08 | 25.0 | 0.32 | 1.7 | 0.01 |
| Remove | 0.05 | 25.3 | 16.8 | 3.2 | 0.01 |

`git` in a repo of 20,000 files, in milliseconds:

| | local | cache 1 s | change messages |
|---|---|---|---|
| `git status`, first | 15 | 1335 | 1383 |
| `git status`, again at once | 11 | 699 | 46 |
| `git status`, again after 2 s | 12 | 1316 | 18 |
| `git status`, after 5 edits on the server | 16 | 708 | 21 |

What limits it is the round trip and not the speed. A program that works on one
file after the other waits for each answer: a new file needs a look-up, the
creation, and the write that `close` waits for. With 16 threads and a cache of one
second, writing, reading and removing are 8 to 15 times faster, and listing is not. With a round trip of 1 ms and an earlier version the times were
about double (write 95 s).

What helps, in the order of its effect:

- Change messages, so that nothing that is known is asked again (measured above).
- Reading the next small files of a folder in advance. With change messages, the
  first read takes 2.6 s with it (the table) and 14.6 s without it. The second value
  is from a run while the computer had more other work.
- Not measured: sending the lists of the subfolders with the list of a folder. The
  first `git status` waits mostly for 1,000 lists.
- Work with many small files, such as a build or a `git clone`, belongs on the
  guest's own disk, or on a dev machine that syncs the folder into the guest (step
  S5 of server mode).

## 3. An ISO file as the CD drive of a VM

A 734 MB ISO file on the mount was the CD of a Linux guest. The SHA-256 of a 734 MB
file on it was right in each run. It was read at 82 MB/s with change messages, at 91
MB/s with the cache of one second, and at 278 MB/s from a local folder.

## 4. A Linux guest with the folder as a shared folder

The whole lab folder was on the mount: the lab file, `.vmlab`, the disk overlays of
both guests and the shared folders. A Linux and a Windows guest that existed already
started from it in 22 s together. The share is served by the virtio-fs device of vmlab-hv.

| | mount, change messages | mount, cache 1 s | local folder |
|---|---|---|---|
| Write 512 MiB with `fsync` | 59 MB/s | 76 MB/s | 383 MB/s |
| Read 512 MiB | 115 MB/s | 116 MB/s | 3.2 GB/s |
| 500 small files: write, read, remove | 2218, 111, 788 ms | 2232, 851, 786 ms | 175, 88, 70 ms |
| Rename over an open file, deleted open file, shared mmap, `O_DIRECT` | right | right | right |
| `flock` and `fcntl` locks between two programs of the guest | right | right | right |
| Sparse file of 1 GiB, `SEEK_DATA` | right, takes no space | the same | the same |

The disk had other work, so its write speed changes much: an earlier run gave 74 MB/s
on the local folder. After the tests all files of the shared folders were the same on
the mount and on the client.

What the device needs from the file system, and what FUSE gives:

| Needed by the device | On the mount |
|---|---|
| File handles by `O_PATH`, opened again through `/proc/self/fd` | works, also after a rename |
| `openat`, `renameat2`, `linkat`, `mknodat` of normal files, `utimensat`, `fchownat` with an empty path | works |
| Stable inode numbers, to see if a name still means the same file | works when the server hands on the numbers of the client |
| `getdents64` with positions that stay valid | works |
| Extended attributes, `fallocate`, locks | not used: the device does not pass them to the host |

What the mount does not give: file flags (`chattr`, so also no NOCOW on btrfs), Unix
sockets and other special files, and the locks of a program on the client.

## 5. A Windows guest through Samba

The `smbd` that vmlab starts served a folder of the mount to Windows Server 2025.
Each result was the same as on a local folder, with change messages and with the cache
of one second.

| | mount, change messages | mount, cache 1 s | local folder |
|---|---|---|---|
| Write 256 MiB | 109 MB/s | 101 MB/s | 242 MB/s |
| Read 256 MiB and compute the hash | 31 MB/s, right | 27 MB/s, right | 29 MB/s, right |
| 500 small files: write, read, remove | 4680, 645, 1089 ms | 4726, 1677, 1254 ms | 710, 699, 411 ms |
| Rename a file, a folder with files, over an existing file | right | the same | the same |
| Second program opens a file that is held without sharing | refused | the same | the same |
| Second program reads a file that is open with sharing | right | the same | the same |
| Second program locks the same bytes | refused | the same | the same |
| Remove a file that is open | refused | the same | the same |
| Create `Readme.TXT`, open `README.txt`, rename to other case | right | the same | the same |
| Name of 204 letters, path of over 300 letters, name outside of ASCII | right | the same | the same |

The databases of Samba in `.vmlab/smb` work on the mount (they use `mmap` and
`fcntl` locks), but each change in them waits for an `fsync` on the client's disk.

## 6. Who can reach the mount

The result is the same with change messages and with the cache of one second.

| Program | Reaches the mount |
|---|---|
| The daemon, vmlab-hv and `smbd`, all of the same account | yes |
| A sandbox of the same account (`bwrap --unshare-all`), read and write | yes |
| A user namespace of the same account | yes |
| A second account of the server | no, `EACCES` |
| Root | no, `EACCES`. Root can remove the mount |
| A container that Docker starts, with the folder as a volume | no, Docker cannot use the path |

vmlab starts these programs and its sandboxed helpers under its own account. The
option `allow_other` is not needed, and so no change of `/etc/fuse.conf`.

## 7. The connection drops

Programs read a large file, copied one, wrote with `fsync`, wrote files with
`close`, used an open file and listed folders while the connection went down. "Cut"
closes the connection. All rows are with change messages. "Silent" lets it stand and passes nothing. After it, each
record that was reported as finished was looked for on the client.

| | Result | Longest wait of a program |
|---|---|---|
| Cut and silent, 5 s | everything goes on, nothing lost, the copy is equal | 6.2 s |
| Cut and silent, 2 minutes | everything goes on, nothing lost, the copy is equal | 121 s, silent 125 s |
| Cut for 2 minutes, limit of 20 s | calls end with `EIO`, work again after the return, nothing finished is lost | 21 s |
| File server killed, started again after 5 s | open files go on, nothing lost | 5.3 s |
| `kill -9` of a program that waits | ends within 0.1 s. With an earlier version up to 1.6 s after a silent drop | |
| `fusermount3 -u` with open files | refused at once (busy). `fusermount3 -uz` removes the mount at once | |
| Mount program killed | calls end with `ENOTCONN`. The mount can be removed when no program has a file open, and with `-uz` at once | |
| Linux guest, writes with `fsync` to the share and to its own disk, cut for 2 minutes | goes on, nothing lost, no error in the guest's kernel log | 120 s |
| Windows guest, writes files on the Samba share, cut for 2 minutes | one write ended with an error, Samba connected again by itself, nothing finished is lost | 121 s |

The mount must never be a plain folder by accident: after `fusermount3 -uz` a program
that went on wrote its files into the empty folder below the mount point, on the
server's own disk (D15).

## 8. When a change on the client is seen on the server

The longest of 12 tries at 0.5 ms:

| Change on the client | cache 1 s | change messages | kernel write-back |
|---|---|---|---|
| Content of the same length | 0.001 s | 0.002 s | **never** (3 s waited) |
| File got longer | 0.003 s | 0.002 s | **never** (3 s waited) |
| File replaced by a rename | 0.003 s | 0.004 s | 0.003 s |
| New file, looked for before | 1.0 s | 0.002 s | 1.0 s |
| New file in a list | 0.001 s | 0.003 s | 0.001 s |
| Removed file | 1.0 s | 0.002 s | 1.0 s |
| Content through a file that stays open | 1.0 s | 0.002 s | **never** (3 s waited) |

With the cache of one second, each `open` asks the client, so an opened file is
always the present one. A guest has a cache of its own on top of this one.

## 9. The library

| | `fuser` 0.23.0 | `fuse3` 0.10.0 | `fuse-backend-rs` 0.14.0 |
|---|---|---|---|
| Licence | MIT | MIT | Apache-2.0 and BSD-3-Clause |
| Last version | 2026-12-20 | 2026-11-02 | 2026-02-26 |
| Downloads in 90 days | 2.9 million | 67,000 | 2.1 million |
| Kind | threads; an answer may come later from any thread; also an async interface with or without tokio | async, tokio or async-io | buffers and a server loop of our own |
| Mounts itself | yes, without libfuse | yes | yes |

**Use `fuser`.** The prototype ran on its thread interface: four threads take the
requests, and the thread that reads the connection answers them. No thread waits
for the network. `fuser` changes its interface often (five versions from 20
November to 20 December 2026, most of them with breaking changes), so pin the version and keep it behind one
module. `fuse-backend-rs` is the base of the virtio-fs device already, but the
part used there answers a request inside of its call, so each request that waits for
the network would hold a thread.

The host needs `/dev/fuse` open for all users, `fusermount3` with its setuid bit
(package `fuse3`), and a name for the account in the user database, because
`fusermount3` refuses an account without a name.

## What the design must respect

- D1: The client reports changes. It watches each folder before it lists it, and
  the server drops what it knows of a changed name, file or list. After a gap in the
  messages (a reconnect, an overflow, a moved folder) the server drops everything.
  Without these messages the cache is one second, each `open` asks the client, and
  the server reads no file in advance. An `open` that is answered without the client
  can end in `ESTALE` when the file was just replaced.
- D2: What watches a folder with `inotify` on the server gets nothing from the
  client. The workspace syncer needs the change messages of D1 as a second source.
- D3: Writes go behind, in the mount program. The write-back cache of the kernel must
  stay off: with it the server never sees that a known file changed on the client.
- D4: `close` and `fsync` wait for all writes of the file and report their errors to
  each handle that was open. `fsync` runs `fsync` on the client. Content that failed
  to arrive must leave the page cache of the server.
- D5: The file server keeps its session when the connection drops: the open files and
  the answers that were not confirmed. Each request has a number and is sent again
  after a reconnect, and a request that ran already is not run again. When the file
  server was started again, the files are opened again by name, and only when inode
  and creation time are the same. When the client's computer was started again, writes
  without a finished `fsync` may be gone: the client must send a number of its boot,
  and the server must report an error for these files. The prototype did not do this.
- D6: A limit for the wait is needed, and after it calls end with `EIO`. The kernel
  does not let a waiting program go, also not on `kill -9`, so the mount program must
  look for killed programs and answer their calls. A dead connection needs a sign of
  life: the prototype gave up a silent one after 4 s.
- D7: A program that works on the mount must not be the one that can bring the
  connection back or remove the mount. `vmlab status` in a lab folder on the mount
  waits as long as the connection is down.
- D8: Append is a flag of the single write, not of the open file on the client. The
  kernel writes pages of an `mmap` back through any open handle, and a handle opened
  with `O_APPEND` puts them at the end of the file.
- D9: The mount and everything that uses it run under one account. The numbers of the
  client's user and group are shown as those of the mounting account.
- D10: An answer that was asked for before a change of our own can arrive after it.
  Compare the change time of the file and never go back to an older state.
- D11: A file can have more than one name, and an open file can have none. The server
  must know all names of a file and use an open handle when no name is left.
- D12: The file server opens each path below its root without following a link
  (`openat2` with `RESOLVE_BENEATH` and `RESOLVE_NO_SYMLINKS`).
- D13: Extended attributes answer "not supported" from the start. Then the kernel asks
  one time and not before each write.
- D14: Sockets, locks and databases of the daemon should stay on a disk of the server.
  They work on the mount except sockets, but each change waits for the client's disk.
- D15: The folder below the mount point must refuse writes, or files land on the
  server when the mount is gone. `fusermount3` wants a mount point that its user can
  write to, so open the folder before the mount and take its write right away through
  that handle after the mount (tested).

Not tested: a client that is not Linux, encryption, more than one mount of the same
folder, and a client folder on a network drive.
