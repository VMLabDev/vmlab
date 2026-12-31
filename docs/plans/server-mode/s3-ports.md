# Server mode S3: port forwards on the client, measured

The forwards of [DESIGN.md](DESIGN.md) section 6.8, beside a local forward of a lab on the same
server.

## Verdict

- **One large transfer fills 1 Gbit/s** in both directions (125 MB/s).
- **Without a limit of the network it is about as fast as a local forward**: about 410 MB/s from
  the guest and 550 MB/s to it. What limits both is the network of the lab.
- **A short connection costs one round trip more.** 200 of them, 50 at a time, take the same time
  as through a local forward.

## How it was measured

Client and server were two accounts of one container, with the real port service, link daemon and
client program between them. The guest was a container machine with Python, which answered both labs
in the same way. "1 Gbit/s" is a small relay program between client and server that limits the rate
and adds a round trip of 0.6 ms. `e2e/scenarios/server_ports.py` has the measurement without the
relay.

Each value is the median of six rounds, three and three, with the local and the client forward in
turn. Other work ran on the computer, so differences below 20 % mean nothing.

| | local | client, no limit | client, 1 Gbit/s |
|---|---|---|---|
| Read 512 MiB from the guest, MB/s | 406 | 415 | 125 |
| Write 512 MiB to the guest, MB/s | 544 | 546 | 125 |
| 200 short connections, one after the other, ms for each | 0.44 | 0.51 | 1.8 |
| 200 short connections, 50 at a time, ms for all | 58 | 56 | 56 |
| UDP, 1,200 bytes and back, ms | 0.075 | 0.13 | 0.9 |

A short connection opens, sends 6 bytes, gets them back and closes.

## What a loss does

From `e2e/scenarios/server_ports.py`:

| | The ports of the client | What a program there sees |
|---|---|---|
| Cut of 5 s | Stay open | A reset. A new connection works when the client is back |
| The machine stops and starts | Close, and open again on the same number, also a free port | The same |
| A new client program | Close, and open again on the same number | The same |
| A port is taken by another program | The other ports open | `up`, `port` and `status` name it. It opens some seconds after it is free |

## A client in WSL

Tested by hand with a Windows 11 machine (24H2) of vmlab, WSL 3.0.5 and Ubuntu 24.04, with a user
who is no administrator, and a lab on a server outside of that machine.

| | NAT mode | Mirrored mode |
|---|---|---|
| Microsoft Edge opens `http://localhost:<port>` and `http://127.0.0.1:<port>` | The page of the guest | The page of the guest |
| A free port that vmlab has picked | The same | The same |
| A program of Windows has the port | Named as taken by a program of Windows. The lab runs | Named as taken. The lab runs |
| That program ends | The port opens within 30 s | The port opens |
| No window or command of WSL for 85 s | The page of the guest | Not tested |
| A cut of the connection | Works again without a command | Not tested |
| A UDP forward, from Windows | **Not reached** | Reached |
| A UDP forward, from WSL | Reached | Not tested |

After a change from the NAT mode to the mirrored mode, one port counted as taken for about a
minute, until Windows had let go of it. Then it opened by itself.
