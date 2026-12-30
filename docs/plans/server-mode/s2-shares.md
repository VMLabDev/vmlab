# Server mode S2: the shared folders of a Linux guest, measured

The FUSE test ([t1-fuse.md](t1-fuse.md), section 4) measured a guest on one computer with a
prototype. This is the real code: a Linux guest on the server, its virtio-fs share, the mount
of [DESIGN.md](DESIGN.md) section 6, and the encrypted connection to a client on another
machine.

## Verdict

- **One large file fills 1 Gbit/s** in both directions (119 MB/s written, 118 MB/s read).
- **`git status` in a repo of 20,000 files takes 1.1 to 1.2 times as long** as in a local
  share of the same guest.
- **Writing and removing many small files stays slow**: 3 to 6 times the time of a local
  share, about 4 ms for each new file.
- **A cut and an update lose no finished write.** See "What a loss does" below.

## How it was measured

Client and server were two virtual machines in a lab of vmlab, with 8 processors each and 6 and
8 GiB, Debian 13 with Linux 6.12. The guest ran inside of the server machine, with 4 processors
and 2 GiB. So the guest was nested, and each request to a share cost much more than on a
computer of its own. For that reason there are two local columns: the same guest on the same
server with a folder of the server, and a guest that was not nested.

- "1 Gbit/s" is `tc netem` on both sides, with a round trip of 0.57 ms. "No limit" is the
  virtual network alone, with 0.26 ms.
- All shared folders were in memory (tmpfs).
- The guest dropped its caches before each read, each first list and each first `git status`.
- The large file, the 500 files and `git` are the median of three rounds, the 4,000 files one
  round. Other work ran on the computer, so small differences mean nothing.

## The table

Times in seconds, less is better.

| | local, not nested | local | client, no limit | client, 1 Gbit/s |
|---|---|---|---|---|
| Write 512 MiB with `fsync` | 0.22 | 0.47 | 0.78 | 4.5 |
| Read 512 MiB | 0.18 | 0.51 | 1.8 | 4.6 |
| 500 files of 4 KiB: write | 0.10 | 0.55 | 1.3 | 1.8 |
| 500 files of 4 KiB: read | 0.09 | 0.46 | 0.55 | 0.57 |
| 500 files of 4 KiB: remove | 0.03 | 0.18 | 0.58 | 0.92 |
| 4,000 files of 9 KB in 200 folders: write | 0.83 | 4.4 | 11.1 | 16.6 |
| 4,000 files: list with attributes | 0.05 | 0.18 | 0.34 | 0.47 |
| 4,000 files: read | 0.63 | 3.3 | 4.0 | 4.4 |
| 4,000 files: remove | 0.41 | 1.8 | 5.2 | 10.8 |
| `git status` in 20,000 files: first | 3.0 | 17.2 | 19.3 | 20.6 |
| `git status` again at once | 0.22 | 0.80 | 0.90 | 0.92 |
| `git status` again after 2 s | 0.35 | 1.9 | 2.0 | 2.1 |

At 1 Gbit/s the prototype needed 2.2, 0.85 and 0.79 s for the 500 files, and wrote 76 MB/s.
Its guest was not nested.

## What limits it

- **A large file: the network.** Without a limit it is written at 690 MB/s and read at
  290 MB/s.
- **New and removed files: the round trip.** The client has to confirm each step of a new file:
  the name, the content at `close`, and changed attributes. The guest makes one file after the
  other, and each waits.
- **Reading and `git status`: the virtio-fs device and not the network.** The mount knows the
  folders already, so a look-up costs no round trip. But the guest asks for each file with a
  request of its own, and the device works on one request at a time. A local share has the same
  limit, as the first two columns show. For the same reason several threads in the guest should
  not help as much as they do on the mount itself ([s1-files.md](s1-files.md)). That was not
  measured.

So sources and documents belong in a share. The output of a build, `node_modules` and the like
belong on the disk of the guest.

## What a loss does

From `e2e/scenarios/server_shares.py`, with a guest that wrote files of 300 KB all the time and
noted each one that was closed or synced without an error:

| | What the guest saw | Files at the client |
|---|---|---|
| Cut of 8 s | A pause | All right |
| Cut of 25 s | An error after 20 s, and errors at once until the client was back. No program hung | All that were finished are right |
| New program of vmlab on the server | Nothing | All right |
| New link daemon | "Transport endpoint is not connected" at once, until `vm stop` and `up` | All that were finished are right |

A change of the client was in the guest after 1.1 s at most, with the time of the `exec` that
looked for it.
