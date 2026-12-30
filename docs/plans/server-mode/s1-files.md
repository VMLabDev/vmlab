# Server mode S1: the files of the client, measured

The FUSE test ([t1-fuse.md](t1-fuse.md)) used a prototype without encryption on one
computer. This is the mount of [DESIGN.md](DESIGN.md) section 6 over the real connection,
between two machines. The code is `src/client_mount/` and `src/client_files/`.

## Verdict

- **One large file fills 1 Gbit/s** in both directions (124 MB/s).
- **`git status` again takes about 55 ms** in a repo of 20,000 files, 4 times the local
  time. The first one takes 0.4 s.
- **Work on many small files, one after the other, stays slow**, as the test said: 0.2 to
  1.5 ms for each file. With 16 threads it is 3 to 11 times faster.
- **A cut loses nothing.** A copy went on after 10 s of silence, and its content was right.
  In a longer cut the first access ended with an error after 20 s and the next ones at once.

## How it was measured

Client and server were two virtual machines with 8 processors and 8 GiB each, Linux 7.3,
on one computer. All traffic went through the port service and TLS. Other work ran on the
computer, so small differences mean nothing.

- "1 Gbit/s" is `tc netem` on both sides, with a round trip of 0.59 ms. "No limit" is the
  virtual network alone, with 0.33 ms.
- The folder of the client, and the local folder to compare with, were in memory (tmpfs).
- The server dropped its caches before each read, and before each first list.
- Times of small files with 16 threads, of `git` and of the large file without a limit are
  the median of three rounds. The others are from one round.
- A virtual machine makes each call into the mount program slower than a computer of its
  own, so calls that need no network cost more here than in the FUSE test.

## One large file

2 GiB, with 4 KiB calls 1 GiB.

| | local | no limit | 1 Gbit/s |
|---|---|---|---|
| Write in order, MB/s | 6567 | 993 | 124 |
| Read in order, MB/s | 17042 | 976 | 124 |
| Write in order, 4 KiB calls, MB/s | 3575 | 108 | 107 |
| Random reads of 4 KiB, 1 thread, per s | 1,300,000 | 3,840 | 1,570 |
| Random reads of 4 KiB, 32 threads, per s | 4,890,000 | 69,100 | 30,900 |
| Random writes of 4 KiB, 1 thread, per s | 1,170,000 | 26,100 | 23,200 |

## Many small files

20,000 files in 1,000 folders, about 9 KiB for each file, at 1 Gbit/s. Times in seconds.

| | local | mount | local, 16 threads | mount, 16 threads |
|---|---|---|---|---|
| Write | 0.08 | 29.1 | 0.02 | 2.6 |
| List with attributes | 0.02 | 0.88 | 0.003 | 0.10 |
| List again | 0.02 | 0.17 | 0.003 | 0.04 |
| Read | 0.05 | 4.6 | 0.02 | 1.6 |
| Read again | 0.05 | 3.8 | 0.01 | 1.6 |
| Remove | 0.08 | 12.1 | 0.02 | 1.1 |

- With 16 threads the reads fill the connection.
- "Read again" is slower than in the prototype (0.3 s). The prototype answered an `open` of
  a known file without the client, and such an `open` could end in an error when the file
  was just replaced. The mount does this only for a file whose content it still holds, and
  it holds 32 MiB. The tree has 180 MB, so most files are asked for again.

`git status` in a repo of 20,000 files, in milliseconds:

| | local | mount |
|---|---|---|
| First | 27 | 395 |
| Again at once | 17 | 66 |
| Again after 2 s | 16 | 55 |
| After 5 edits on the server | 16 | 43 |

Without the list of a folder in the kernel (G1) the second one took 150 ms.
