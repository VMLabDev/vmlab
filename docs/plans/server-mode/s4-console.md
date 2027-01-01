# Server mode S4: the console in the native viewer, measured

The pictures of a machine on the server go to the native viewer of the client as changed blocks
without loss. This is what that costs with the real code. The way is in section 6a of
[DESIGN.md](DESIGN.md), and [t2-console.md](t2-console.md) has the first test, which was of the
packing alone.

## Verdict

- **At 1920x1080 all work reaches the rate of the machine**, local and over 1 Gbit/s: 82 pictures
  per second, also with a video. From a key to the changed picture it takes 4 ms for text, 15 ms
  while scrolling and 20 ms beside a video over 1 Gbit/s.
- **At 3840x2160 text work does too**, with 15 ms. Fast scrolling gets about 45 pictures per
  second and a large video about 30, with a delay of 75 to 115 ms.
- **The delay does not grow on a slow connection.** It stays at about two pictures, because no
  more than two are on the way (V2). Over 50 Mbit/s scrolling at 1920x1080 has 20 pictures per
  second and 0.13 s. Text work stays at the full rate.
- **The server needs no graphics card.** All of this is work of the processor.

## How it was measured

The machine, the server, the client and the viewer were a process each on one computer with 32
threads (Ryzen 9 9950X). Other work ran there at the same time, 25 to 35 threads busy, so small
differences mean nothing.

- The machine is the display server of vmlab-hv with painted pictures, and has no guest. It makes
  60 pictures per second and one more at once for each of about 21 keys per second, together about 82.
- Between server and client is the encrypted connection of S0, but not the port service. That
  adds little ([s0-connection.md](s0-connection.md)).
- The viewer is a program that reads the changed pixels of each picture and lets go of it. The
  time to draw the picture on a screen is not in the numbers.
- "1 Gbit/s" is `tc netem` with 1 Gbit/s and 0.25 ms in each direction, 0.55 ms there and back.
  "50 Mbit/s" has 5 ms in each direction.
- "Keys": only a key changes something. "Typing": one more character in each picture. "Scroll":
  60 % of the width is text that moves by three lines each time. "Video": 44 % of the screen has
  another picture with noise each time.
- "Key to picture" is the time until the viewer has the picture that the key changed. "Age" is
  the time from the machine's picture until the viewer has it. Both are the median, and the time
  that 95 % stay below, in ms.
- "Server" and "client" are the processor time of the link daemon's part and of the helper, in
  percent of one thread.

## Local

| Picture | Key to picture | Age | Pictures/s | Server | Client | Mbit/s |
|---|---|---|---|---|---|---|
| 1920x1080 Keys | 3.9 (7.9) | 3.5 (6.7) | 22 | 1 % | 1 % | 0.3 |
| 1920x1080 Typing | 4.0 (8.6) | 3.7 (7.1) | 82 | 4 % | 3 % | 1.3 |
| 1920x1080 Scroll | 10.3 (17.8) | 9.8 (16.6) | 81 | 82 % | 58 % | 205 |
| 1920x1080 Video | 12.1 (15.7) | 11.2 (15.0) | 81 | 129 % | 73 % | 649 |
| 3840x2160 Keys | 10.1 (13.9) | 9.8 (13.5) | 22 | 1 % | 1 % | 0.3 |
| 3840x2160 Typing | 10.8 (18.5) | 9.9 (16.4) | 81 | 6 % | 4 % | 1.3 |
| 3840x2160 Scroll | 75.3 (104) | 68.9 (90.5) | 47 | 233 % | 150 % | 430 |
| 3840x2160 Video | 113 (147) | 98.3 (126) | 28 | 227 % | 140 % | 885 |

## 1 Gbit/s

| Picture | Key to picture | Age | Pictures/s | Server | Client | Mbit/s |
|---|---|---|---|---|---|---|
| 1920x1080 Keys | 4.7 (11.6) | 4.1 (10.8) | 22 | 1 % | 1 % | 0.3 |
| 1920x1080 Typing | 4.4 (6.8) | 3.8 (6.2) | 82 | 4 % | 3 % | 1.3 |
| 1920x1080 Scroll | 15.4 (20.4) | 14.1 (19.5) | 82 | 97 % | 70 % | 207 |
| 1920x1080 Video | 20.2 (27.0) | 19.7 (25.4) | 82 | 138 % | 85 % | 657 |
| 3840x2160 Keys | 11.3 (13.8) | 10.7 (13.2) | 22 | 2 % | 1 % | 0.3 |
| 3840x2160 Typing | 14.6 (23.6) | 12.9 (21.5) | 81 | 6 % | 5 % | 1.3 |
| 3840x2160 Scroll | 81.9 (102) | 77.2 (97.0) | 44 | 232 % | 161 % | 402 |
| 3840x2160 Video | 112 (132) | 99.5 (117) | 30 | 246 % | 152 % | 981 |

## 50 Mbit/s, 10 ms there and back

| Picture | Key to picture | Age | Pictures/s | Server | Client | Mbit/s |
|---|---|---|---|---|---|---|
| 1920x1080 Keys | 14.7 (17.1) | 9.2 (11.4) | 22 | 2 % | 1 % | 0.3 |
| 1920x1080 Typing | 13.9 (15.4) | 8.6 (9.9) | 82 | 4 % | 3 % | 1.3 |
| 1920x1080 Scroll | 131 (153) | 107 (115) | 20 | 23 % | 18 % | 50 |
| 1920x1080 Video | 426 (536) | 363 (371) | 6 | 12 % | 9 % | 50 |
| 3840x2160 Keys | 23.3 (27.7) | 17.8 (22.0) | 22 | 2 % | 2 % | 0.3 |
| 3840x2160 Typing | 29.7 (40.7) | 22.5 (33.1) | 76 | 23 % | 6 % | 1.2 |
| 3840x2160 Scroll | 481 (553) | 384 (391) | 6 | 28 % | 20 % | 50 |
| 3840x2160 Video | 1187 (1507) | 915 (1197) | 2 | 13 % | 10 % | 50 |

A video on a slow connection is what the codec of V6 is for.

## With real machines

`e2e/scenarios/server_client.py` shows a Linux and a Windows machine in `vmlab-hv-viewer`, through
the port service, on a client and a server without a graphics card. Keys that are typed in the
window reach the guest. During a cut the window stays, is black and says in its title that it waits, and after it the picture
is back. The window closes when the machine stops.

## Compared with a machine on this computer

| Part | On a server | Remark |
|---|---|---|
| Keyboard, layouts | same | The viewer sends the place of each key. The layout is that of the guest |
| Grab, release chord, menu of keys, title | same | In WSL there is no grab. The menu sends the keys that Windows takes |
| Lights of the keyboard (Caps Lock and others) | same | |
| Mouse, absolute | same | |
| Mouse, relative | missing | Also on this computer |
| Buttons and vertical wheel | same | |
| Horizontal wheel | missing | Also on this computer |
| Cursor | same | The viewer draws it. An image of more than 1 MiB after packing is not shown |
| The guest follows the size of the window | same | 200 ms after the last change |
| Several screens | missing | Also on this computer: a window shows one screen |
| Text of the clipboard, directions, limits | same | `"clipboard": false` in `server.json` turns it off for a server |
| Files and pictures in the clipboard | missing | Also on this computer |
| Picture | different | The changed blocks, without loss, in shared memory. On this computer the graphics card can share it without a copy |
| After a loss | different | The window waits and connects again in both cases. On a server it closes when the machine is down for 5 s |
| Keys that are down at a loss | same | The guest gets them up when the server sees the loss |
| Sound | different | vmlab-hv plays on the server, and the window plays on the client: [s4-sound.md](s4-sound.md) |
| Microphone | different | Off until the user turns it on in the menu of the window. On this computer the guest has it all the time |
| Windows of shared apps (`vmlab app`) | missing | Not a part of S4 |

## What limits it

- **At 1920x1080: the machine.** The connection has room for more.
- **At 3840x2160: the processor on both sides, and the video also 1 Gbit/s.** Packing and unpacking
  use up to four threads each. With one thread on the client, that thread was busy all the time.
- **At 3840x2160 the display server of vmlab-hv too.** It copies the whole picture into the shared
  memory for each new one, also when little has changed, and one thread of it was busy nearly
  all the time. After a picture that a reader did not take, it names the whole picture as changed,
  and the link daemon then compares all of it.

## Again

```text
cargo test --release --lib remote_console::measure::console -- --ignored --exact --nocapture
```

It takes about 35 s. For a wire, in a network namespace of its own, so that nothing of the
computer changes: `unshare -rn bash wire.sh <the test program>`, with this as `wire.sh`:

```sh
set -e
ip link set lo up
tc qdisc add dev lo root handle 1: prio bands 3 priomap 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1 1
tc qdisc add dev lo parent 1:1 handle 10: netem rate 1gbit delay 250us limit 10000
tc qdisc add dev lo parent 1:2 handle 20: netem rate 1gbit delay 250us limit 10000
tc filter add dev lo parent 1: protocol ip prio 1 u32 match ip dst 127.0.0.2/32 flowid 1:1
"$1" remote_console::measure::console --ignored --exact --nocapture
```
