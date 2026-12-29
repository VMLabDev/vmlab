# Server mode S0: the encrypted connection, measured

The FUSE test ([t1-fuse.md](t1-fuse.md)) ran without encryption. This is what the
connection of [DESIGN.md](DESIGN.md) section 2 costs with it. The code is `server/link/`.

## Verdict

- **One stream fills 1 Gbit/s**, with and without TLS.
- **Without a limit, one stream with TLS reaches about 3 GB/s**, 2.5 to 4.2 GB/s in three
  rounds. That is above 10 Gbit/s.
- **TLS costs 0.03 to 0.17 s of processor time for each GB on each side.** At 1 Gbit/s a
  side uses about 6 % of one thread or less for the whole connection.
- **A small message beside a full transfer takes 2.1 to 2.8 ms at 1 Gbit/s**, and 0.6 ms
  when the connection is idle. TLS changes neither. The rest is data that the socket has
  already and that nothing can overtake (C19).

- **The way through the port service costs little.** One stream still fills 1 Gbit/s and
  reaches about 3 GB/s without a limit. At 1 Gbit/s a small message beside a stream to the
  client takes 4.0 ms in place of 2.6 ms.

## How it was measured

Client and server were two processes on one computer with 32 threads. Other work ran there
at the same time, about 20 threads busy, so small differences mean nothing. Each value is
the median of three rounds.

- "No limit" is the loopback device.
- "1 Gbit/s" is a third process between the two. It holds each piece of data back for as
  long as a wire of 1 Gbit/s with 0.25 ms in each direction would.
- "TCP alone" has no frames: it is what the test itself costs. "Frames" is the whole
  connection without encryption.
- The port service is not part of the first tables. The last section has the way through it.
- Processor time is that of the whole process, in and out of the kernel, with the program
  that makes or takes the data.

Again: `cargo test --release -p vmlab-port --test measure -- --ignored --exact connection
--nocapture`. It takes one and a half minutes, and measures the port service too.

## One large stream

Speed in MB/s, then the processor time of client and server in seconds for each GB.

| | TCP alone | Frames | Frames and TLS |
|---|---|---|---|
| No limit, to the server | 11654, 0.05 and 0.04 | 6004, 0.13 and 0.10 | 2753, 0.25 and 0.27 |
| No limit, to the client | 10743, 0.06 and 0.05 | 5273, 0.18 and 0.11 | 3148, 0.29 and 0.21 |
| 1 Gbit/s, to the server | 125, 0.16 and 0.24 | 125, 0.21 and 0.37 | 125, 0.32 and 0.51 |
| 1 Gbit/s, to the client | 125, 0.51 and 0.13 | 125, 0.48 and 0.19 | 125, 0.51 and 0.24 |

At 1 Gbit/s a GB costs more than without a limit, because the data comes in small pieces
and each one wakes the program.

## The delay of a small message

One byte there and back on an interactive channel, in ms: the median and the time that
99 % stay below.

| | TCP alone | Frames | Frames and TLS |
|---|---|---|---|
| No limit, idle | 0.03, 0.11 | 0.06, 0.19 | 0.06, 0.19 |
| No limit, beside a stream to the server | | 0.22, 2.73 | 0.11, 1.89 |
| No limit, beside a stream to the client | | 0.14, 2.50 | 0.14, 1.43 |
| 1 Gbit/s, idle | 0.55, 0.61 | 0.55, 0.67 | 0.59, 0.74 |
| 1 Gbit/s, beside a stream to the server | | 2.33, 3.14 | 2.11, 3.13 |
| 1 Gbit/s, beside a stream to the client | | 2.66, 3.31 | 2.67, 3.40 |

The longest of all with TLS at 1 Gbit/s beside a stream was 4.5 ms. TCP alone has no value
beside a stream, because it would need a second connection for the small message.

## Through the port service

Here the client talks to the port service, which ends TLS and passes the bytes to a link
daemon in a third process. It was measured later than the tables above, with 2 s for each
transfer, so it has its own column for TLS without the service. Each value is the median of
three rounds, and about 20 threads of other work ran on the computer.

Speed in MB/s, then the processor time of client, server and port service in seconds for
each GB.

| | Frames and TLS | Through the port service |
|---|---|---|
| No limit, to the server | 3159, 0.24 and 0.24 | 2759, 0.27, 0.14 and 0.30 |
| No limit, to the client | 3207, 0.27 and 0.21 | 3024, 0.29, 0.18 and 0.22 |
| 1 Gbit/s, to the server | 125, 0.40 and 0.48 | 125, 0.44, 0.36 and 0.76 |
| 1 Gbit/s, to the client | 125, 0.76 and 0.40 | 124, 0.72, 0.32 and 0.40 |

At 1 Gbit/s the service uses about 10 % of one thread. In one round without a limit the
stream to the client reached only 804 MB/s. The other two had more than 3 GB/s.

The delay of a small message in ms: the median and the time that 99 % stay below.

| | Frames and TLS | Through the port service |
|---|---|---|
| No limit, idle | 0.10, 0.47 | 0.16, 0.60 |
| No limit, beside a stream to the server | 0.17, 2.03 | 0.50, 3.10 |
| No limit, beside a stream to the client | 0.25, 1.90 | 0.55, 2.20 |
| 1 Gbit/s, idle | 0.67, 1.22 | 0.68, 0.90 |
| 1 Gbit/s, beside a stream to the server | 2.13, 3.29 | 2.16, 3.29 |
| 1 Gbit/s, beside a stream to the client | 2.63, 3.52 | 3.97, 4.93 |

Beside a stream to the client the message also waits behind what the socket pair and the
service hold (C19). The longest of all at 1 Gbit/s was 5.2 ms.
