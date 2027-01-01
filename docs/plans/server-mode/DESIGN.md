# Server mode: the design

> **Unfinished.** This is the design for the steps S0 to S6 of [PLAN.md](PLAN.md).
> Nothing of it is in a release.

Each rule has a code, so that code, tests and the security review can name it. `D1` to
`D15` are the rules of [t1-fuse.md](t1-fuse.md), and "the FUSE test" is that document.
S0 to S6 are the steps of the plan. The threat model is section 12.

When the code shows that a rule is wrong, the card that finds it changes the rule here
and says why.

## 1. The parts

| Part | Runs as | One for each | Does |
|---|---|---|---|
| **Port service** (`vmlab-port`) | system account `vmlab-port`, no root rights | server | Owns the TCP port and the key of the server, ends TLS, knows which client key belongs to which account, does the pairing, passes the bytes of a connection on |
| **Link daemon** (`vmlab __linkd`) | the account of the user | account on the server | Speaks the protocol with the client, starts vmlab commands, mounts the folders of the client |
| **Supervisor**, **lab daemons** | the account of the user | as today | As today. They do not know the connection |
| **Client program** (`vmlab __clientd`) | the user of the client | user on the client | Holds one connection to each server in use, serves files, change messages and ports |
| **CLI** (`vmlab`) | the user of the client | command | Finds the server of the lab, hands the command to the client program, shows the output |

"The daemon of the user" in the plan is the link daemon, the supervisor and the lab
daemons together.

```
 client                                    server
+----------------+                        +-------------------------------------------+
| vmlab (CLI)    |                        | vmlab-port       (account vmlab-port)     |
|   | unix socket|   one TCP connection   |   TLS ends here, bytes are passed on      |
| client program |<======================>|   | socket pair, one for each connection  |
|   files, ports |   TLS 1.3, the keys    |   |                                       |
+----------------+   of both sides pinned | link daemon      (account of the user)    |
                                          |   |- FUSE mount of the client's folders   |
                                          |   `- vmlab <command> -> supervisor,       |
                                          |                         lab daemons       |
                                          +-------------------------------------------+
```

- **P1.** The link daemon is a process of its own, and not a part of the supervisor.
  The supervisor and the lab daemons open paths on the mount, and a program that waits
  on the mount must not be the one that brings the connection back or removes the
  mount (D7). The mount also outlives a restart of the supervisor, which leaves the
  labs running (PRD §3.1).
- **P2.** The link daemon does no file operation below its own mount, except for the
  mount and its removal. The start of a command is a trap here: the new process changes
  into a folder of the mount, and the call that starts it waits for that. So each start
  has a thread of its own, and none of them serves the mount or the connection.
- **P3.** The link daemon starts the same `vmlab` program that the user would start on
  the server. So the server's CLI, supervisor and lab daemons are of one build, as PRD
  §3 demands, and the client can be of another build.
- **P4.** The port service is a program of its own with few dependencies: TLS, JSON,
  sockets. It links none of the code for labs, images or guests.

- **P5.** The CLI reaches the client program over the unix socket
  `$XDG_RUNTIME_DIR/vmlab/client.sock` (mode 0600). It lies in the runtime directory that
  vmlab has today: mode 0700, owned by the user, and refused when somebody else owns it,
  also at its place in `/tmp` when `XDG_RUNTIME_DIR` is not set. The client program serves
  only callers whose uid is its own, and the CLI checks the uid of the other end in the
  same way. The kernel names both (`SO_PEERCRED`). The client program opens no other way
  in for commands. Each message on it is JSON with its length before it, and both programs
  are one build: a client program of another build is asked to leave, and the command starts
  its own. The command names the server and what it wants, a connection or a channel of the
  kind `command`. It gets the build of the server, or the reason why the server is not
  there. After that the socket is the channel, byte for byte, and its end is the end of the
  channel. A connection belongs to one pairing (address, key of the server and own key) and
  not to the name of the server. When the entry on disk is another one or is gone, the
  client program ends the connection, and a command gets one from the new entry. So a name
  that was paired again never leads to the old account. Before a command that needs files,
  the CLI gives the program the list of the lab for this server (F8), and goes on when the
  list is on the disk. The log is
  `~/.local/state/vmlab/clientd.log`.

**Who starts whom**

| Part | Started by | Ends |
|---|---|---|
| Port service | systemd, as a system unit | with the machine |
| Link daemon | systemd, as a user unit of the account | with the machine |
| Supervisor | a user unit that runs `vmlab daemon start`, or any command, as today | as today |
| `vmlab <command>` on the server | the link daemon | with its work, see section 9 |
| Client program | the first command that needs a server | 60 s after nothing needs it |

The client program is needed while a command runs, and while a lab on a server uses
folders or ports of this client. On normal Linux it starts in a scope of its own, as the
supervisor does. In WSL it starts through `wslg.exe`, so that WSL does not stop while it
runs. The rules WS1 to WS8 of [t3-wsl.md](t3-wsl.md) hold for it.

## 2. The connection

### 2.1 TLS

- **C1.** TLS 1.3 only, over TCP. The default port is **8655**. IANA lists the range
  8616 to 8664 as unassigned (2026-12-28), and it is below the range from which Linux
  takes outgoing ports. The administrator can choose another one.
- **C2.** Both sides prove a key in the handshake. The keys are Ed25519 keys, sent as
  raw public keys (RFC 7250). There is no certificate, no name, no date and no
  authority, so nothing of them can be checked wrongly. A side that offers only
  certificates is refused.
- **C3.** Each side compares the whole public key of the other side with the stored
  one. During a pairing the client has only the fingerprint, and compares that. The
  fingerprint is the SHA-256 of the DER `SubjectPublicKeyInfo`, all 256 bits. Its text
  is `sha256:` and 43 characters of base64 in the form for URLs, without padding.
- **C4.** No resumption, no session tickets and no early data, on both sides. A ticket
  would let a removed client come back, and early data can be sent again by an
  attacker.
- **C5.** The key exchange offers X25519MLKEM768 first and X25519 second. The cipher
  suites are the three of TLS 1.3 that the library has.
- **C6.** No key log, also not by an environment variable.
- **C7.** In TLS 1.3 the client ends the handshake before the server has checked the
  client's key. The client treats the connection as up only after it has read the
  first answer of the server (section 2.2).

**The library: `rustls` with `tokio-rustls`.**

| | |
|---|---|
| Licence | `rustls`: Apache-2.0, ISC or MIT. `tokio-rustls`: MIT or Apache-2.0. Both fit |
| Upkeep | `rustls` 0.23.49 is from 2026-12-11, with 374 million downloads in 90 days. Faults are published in the RustSec database |
| Size | `Cargo.lock` has both already, because `reqwest` uses them for registries. The cryptography is `aws-lc-rs`, also there already. No new package comes in for TLS |
| What we need | Raw public keys, a check of our own for the other side's key, TLS 1.3 only: all in 0.23 |

- **C8.** `Cargo.toml` names `rustls` 0.23.49 or later. The card that adds it looks
  into the RustSec database again, and so does the security review. The one of S0 did it on
  2026-12-29 ([s0-review.md](s0-review.md)).
- **C9.** `reqwest` turns on more features of `rustls` than server mode needs, TLS 1.2
  among them, and Cargo joins the features of one build. So the code states the version,
  the suites and the key exchange itself and takes no default.
- Not taken: `openssl` (a C library of the host, with raw public keys only in new
  versions), `snow` (the Noise protocol, but the plan says TLS), a certificate that
  each side signs itself (more to parse, and `rcgen` as a new package, for no gain).

### 2.2 The first bytes

All numbers are little-endian. These parts never change their form, so that two builds
of any age can tell each other what is wrong.

1. The client sends 9 bytes: `VMLABSRV` and a purpose, 1 for "connect" and 2 for "pair".
   For "pair" the pairing message follows at once.
2. The port service answers with one byte:

| Byte | Purpose | Meaning | What the client says |
|---|---|---|---|
| 0 | connect | The connection goes to the link daemon. All later bytes are its bytes | |
| 0 | pair | Paired. The pairing answer follows, and then the connection ends | The name of the account |
| 1 | connect | The link daemon of the account does not run | The daemon of your account does not run on the server, and how to start it |
| 2 | both | Too many connections | Try again later. For "connect" the client does so by itself |
| 3 | connect | The key is not known (C11) | As in C10 |
| 4 | other | The service does not know this purpose | Update vmlab on the server |
| 5 | pair | The code is not valid (A5), or the message is broken | The code is wrong, too old or used. Run `vmlab server pair` again |
| 6 | pair | This key is paired already (A8). The service says so without reading the message | This key is paired already |
| 7 | pair | The account has too many clients | Remove a client on the server first |
| other | | Unknown | Update vmlab on this machine |

   After each byte except for 0 the service closes the connection.
3. For "connect", client and link daemon send each other a **hello**: a length (`u16`, at
   most 512), the lowest and the highest version that the side speaks (`u16` each), the
   build as text for messages, and from the client a session number of 16 random bytes.
   Each side sends its own without waiting for the other one, and has 10 s to get it.

The two messages of the pairing. A text is one byte for its length and then UTF-8:

| Message | Content | Longest |
|---|---|---|
| Pairing message | length `u16` of the rest, code (16 bytes), name of the client (text, 1 to 64 bytes) | 83 bytes |
| Pairing answer | length `u16` of the rest, number of the client (16 bytes), name of the account (text), name of the server (text) | 530 bytes |

  A length that is over the limit or does not fit the content makes the message broken. So
  does a name with a control character or one that changes the direction of the text.

- **C10.** A key that is not known, while no pairing is open, gets the TLS alert
  `access_denied` and nothing else: no version, no name, no reason. The client then says:
  "This server does not know this machine. It was removed there, or the server was set up
  again. Pair it again." During `vmlab server add` it says the text of byte 5.
- **C11.** While a pairing of any account is open, the service has to finish the handshake
  with a key that is not known. With the purpose "connect" this key gets byte 3 and the
  connection ends. With the purpose "pair" it gets the answer to its pairing message. In
  both cases it learns nothing about versions, accounts or clients. So somebody without a
  pairing can see three things: that a TLS server is there, its public key, which TLS 1.3
  sends before it knows the client, and if some pairing is open.

### 2.3 The version

- **C12.** Only this protocol has a version: the frames, the kinds of channels and their
  messages. Version 1 is the one of the first release. Until then all may change without
  a new number.
- **C23.** The parts of section 2.2 have no version, because their form is fixed from the
  first release on: the 9 bytes, the answer byte, both messages of the pairing and the
  hello. They change only by a new purpose or a new answer byte, and the old ones stay.
  So the side to update is always known: byte 4 means the server, and an unknown byte
  means the client. A version for the pairing would have to be told to strangers.
- **C13.** Both sides take the highest version that both speak. When there is none, the
  side with the lower highest version is the old one, and both print the same thing:

```
This vmlab (0.52.0) and the vmlab on the server "lab" (0.61.0) cannot talk to each other.
Update vmlab on this machine.
```

  or "Update vmlab on the server."
- **C14.** Builds that differ with a common version work together. A command or an
  option that the server's vmlab does not know is refused by it as usual.

### 2.4 Frames

A frame has a header of 8 bytes and up to 16,376 bytes of data. So each frame fits
into one TLS record, and a key press waits for at most one frame of another channel.

```
length u16 | type u8 | flags u8 | channel u32 | data (length bytes)
```

| Type | | Meaning | Data |
|---|---|---|---|
| `OPEN` | 1 | Open a channel | Its kind `u16`, the first window of the sender `u32`, the data of the kind |
| `ACCEPT` | 2 | The channel is open | The first window `u32` |
| `REFUSE` | 3 | It is not | A code `u16` (1 too many, 2 unknown kind, 3 not allowed) and a text |
| `DATA` | 4 | Bytes of the channel | The bytes, at least one |
| `WINDOW` | 5 | The receiver allows more bytes | How many more `u32` |
| `END` | 6 | The sender has no more data. The other direction stays open | |
| `RESET` | 7 | The channel ends at once. What waits in it is dropped | A code `u16` (1 cancelled, 2 bad message) |
| `PING`, `PONG` | 8, 9 | Sign of life | 8 bytes that come back |
| `BYE` | 10 | The connection ends in order, and all channels with it | A code `u16` (1 ended, 2 going down, 3 key used twice) |

`PING`, `PONG` and `BYE` have the channel 0, and the channels count from 1. No flag has a
meaning yet, so each must be zero.

- **C15.** The frames are our own code, in one module without I/O, with a fuzz target.
  The frames of the guest agent (`guest/agent-proto`) are the model, but are not used
  again: they have no order of importance, and a marker to find the start again that a
  TCP stream does not need. `yamux` has no order of importance either. QUIC has
  separate streams, but over UDP, and it would move the end of TLS and the hand-over
  to the account. S6 may look at it again.
- **C16.** Only the client opens channels. The server never opens one. What the server
  wants from the client (files, ports) it can ask only on a channel that the client
  opened for that. A channel number is not used again in one connection. Each `OPEN` has
  the number after the one before it, so a side can tell a channel that was never opened
  from a closed one without a list of the closed ones.
- **C17.** A frame that breaks a rule ends the connection: a length over the limit, an
  unknown type, data for a channel that was never opened, data over the window. Frames
  for a channel that was just closed are read and dropped. A `RESET` can be the first
  answer to an `OPEN`: a program may take a channel and let go of it at once.
- **C24.** A side answers only the newest `PING`, and a client that opens more than 1,024
  channels without reading the answers loses the connection. Else a side that sends and
  never reads could fill the memory of the other one with answers.
- **C25.** The side that sends `BYE` waits up to 2 s until the other one has closed the
  connection. A close at once could throw the `BYE` away on its way. The 2 s start with the
  end and hold for all that is left, also for a write that the other side does not take.
  After them this side closes the connection. A side that still wants its data to arrive
  ends its channels first and reads them to the end.

### 2.5 Kinds of channels

| Kind | | Class | Step | Content |
|---|---|---|---|---|
| `status` | 1 | interactive | S0 | The state of the link daemon, for messages |
| `command` | 2 | interactive | S0 and S1 | One vmlab command: section 8 |
| `files` | 3 | bulk | S1 | Requests of the server for files of the client: section 6.5. The client opens the channel |
| `changes` | 4 | interactive | S1 | Change messages of the client (D1) |
| `vnc` | 5 | interactive | S1 | One VNC connection to a machine. The data of `OPEN` is its name, `lab/machine` |
| `forward` | 6 | bulk | S3 | One connection to a port forward, or the datagrams of one peer: section 6.8 |
| `ports` | 7 | interactive | S3 | Which forwards run, and which of them are open on the client: section 6.8 |
| `picture` | 8 | interactive | S4 | The pictures of a machine without loss: section 6a. The data of `OPEN` is as for `vnc` |
| `input` | 9 | interactive | S4 | Keys, buttons and the pointer to a machine, and its cursor back: section 6a |
| `clipboard` | 10 | bulk | S4 | One request for the clipboard of a machine: section 6a |
| `sound` | 11 | interactive | S4 | What a machine plays: section 6a |
| `microphone` | 12 | interactive | S4 | The microphone of the client for a machine, when its user turned it on: section 6a |

The later cards add the messages of their kinds to this document.

`status`: the server sends one message, JSON with the `build` of the link daemon, the
name of the `account` and the name that the server has for the `client`, and ends its
data. A kind that the link daemon cannot serve yet gets `REFUSE` with the code 2.

`vnc`: the link daemon connects to the private VNC socket of the machine, in the runtime
directory of the account, and copies bytes both ways until one side ends. It opens no port.
A name that is not made of two DNS labels, and a machine without a console, get `REFUSE`
with the code 3. A connection has at most 32 consoles at a time. A `picture` channel counts as
one, and so many channels of each of the kinds `input`, `clipboard`, `sound` and `microphone`
may be open beside them.

- **X10.** `vmlab console` runs in two steps. First the command runs on the server like each
  other one, and only looks: which lab the folder means, if the machine is there, runs and
  has a screen. So the messages are those of today, and the link daemon opens no file of the
  client (P2). When the client has the native viewer, a helper on the client shows the machine in
  it (section 6a). Else the client opens a port on its own `127.0.0.1` with the password of
  PRD §11, or a private socket for a viewer from the user's settings, and each viewer gets a
  `vnc` channel. After a cut the picture ends. The port stays, and a viewer that connects
  again gets the picture back. `--clipboard` needs the native viewer, as on the same computer
  (I12).

`command`: the client sends one message, JSON with the `words` of the command, the present
`folder`, the name of the `lab`, the allowed `variables`, if `input` follows, and the
`terminal`: which of input, output and errors it is, if each key goes to the server as it is
pressed (`keys`), and its `size`. After that both sides send messages with one byte for their
kind before the content:

| From | Kind | Content |
|---|---|---|
| Client | 1 input | Bytes |
| Client | 2 end of the input | Nothing |
| Client | 3 size | JSON with `columns` and `rows` |
| Client | 4 Ctrl-C | Nothing |
| Server | 1 output, 2 errors | Bytes |
| Server | 3 end | JSON with the exit code or the signal. Nothing follows it |
| Server | 4 started | Nothing. The command runs, and what it changes may happen from here on |
| Server | 5 taken | How many bytes of input the command has taken, 4 bytes, the lowest first |

The client has at most 64 KiB of input on the way that is not taken. So input that nobody
reads fills neither the memory of the server nor the channel, and Ctrl-C gets through. A
client that sends more has broken a rule and counts as gone. When the client goes away
before the end, W6 holds. A command that is refused ends with a text for errors and an exit
code, as one that fails. A connection has at most 64 commands at a time, because each one is
a process.

### 2.6 Order and flow control

- **C18.** Three classes. *Control* (all frames except `DATA`) goes first.
  *Interactive* goes before *bulk*, but one of eight data frames is a bulk frame when
  one waits, so that nothing stands still. Channels of one class take turns, frame by
  frame.
- **C19.** What is written can no longer be overtaken, so little may wait below the
  frames. TCP sockets get `TCP_NODELAY` and a `TCP_NOTSENT_LOWAT` of 128 KiB, the
  socket pair to the port service gets send buffers of 64 KiB, and the port service
  holds at most 64 KiB for each direction. A side hands at most 64 KiB to its socket at
  once. At 1 Gbit/s this is about 2 ms ([s0-connection.md](s0-connection.md) has up
  to 2.7 ms without the port service and 4.0 ms with it). On a slow
  connection it is too much (0.4 s at 5 Mbit/s), and S6 makes the numbers follow the
  measured speed.
- **C20.** Each direction of each channel has a window. The sender may have only that
  many bytes on the way that the receiver has not used yet. A window starts at 64 KiB and
  grows up to 4 MiB while the reader keeps up. For `files` and `forward` it starts at
  1 MiB, as far as C21 allows. The receiver opens a window again when half of it is used,
  and doubles it when that took less than 100 ms.
- **C21.** The first 64 KiB of the window of each channel are always there. All that the
  windows of one connection have above their first 64 KiB comes out of one store of
  32 MiB for each receiver. When the store is empty, a new channel starts with 64 KiB and
  no window grows. A channel gives its part back when it ends. So 1,024 channels have
  64 KiB each at any time, and a receiver never holds more than 64 + 32 = 96 MiB.
  A whole message that a program has read is outside of this, so a program limits on how
  many channels it reads messages at a time.

A side that never reads one channel stops only this channel. A side that reads nothing
is found by the missing `PONG` (section 9).

### 2.7 Limits

| What | Limit | Over it |
|---|---|---|
| Time for the handshake and the first 9 bytes | 10 s | closed |
| Connections that are not known yet, in total | 64 | the oldest one of the address with the most is closed |
| The same, for one address (IPv4) or one /64 (IPv6) | 8 | the new one is closed |
| New connections of one address | 20 in one second | closed before TLS |
| New connections in total. It bounds the memory for the counts of the addresses | 1,024 in one second | closed before TLS |
| Handshake data of a side that is not known | 64 KiB | closed |
| Time in which a client takes 64 KiB from the service | 30 s | closed |
| Time for the other direction after one has ended | 3 s | closed |
| Time for the pairing message after them | 10 s | closed |
| Pairing message | 83 bytes | byte 5, closed |
| Live connections for one client key | 1 | the new one replaces the old one (W3) |
| Clients for one account | 32 | byte 7, closed. The code stays valid, so the same command works after a removal |
| Channels in one connection. One counts until both directions have ended and the program has let go of it | 1,024 | `REFUSE` |
| Refusals that the client has not read | 1,024 | closed |
| Data of the kind in `OPEN` | 1 KiB | closed |
| Text of a `REFUSE` | 512 bytes | closed |
| One message in a channel (not the content of files) | 1 MiB | `RESET` |
| Data in one request for file content | 1 MiB | `RESET` |
| Requests for files without an answer | 256 | the server waits |
| Pictures on the way that the viewer has not shown | 2 | the server waits (V2) |
| One side of a picture, and all of its pixels | 16,384 pixels, 256 MiB | the client ends the channel |
| One display message in `input`, after unpacking | 4 MiB and 24 bytes | the reader ends the channel |
| One text in `clipboard` | 16 MiB | the reader ends the channel |
| One display message in `sound` and `microphone`, after unpacking | 128 KiB | the reader ends the channel |
| Sound that waits for the connection | 300 ms | the piece is left out |
| Sound that waits in the client, and in vmlab-hv for the microphone | 250 ms, and 1 s in all | what is too much is cut out |
| Sound that waits in the PulseAudio server of the client | 21 ms, and twice as much each time that it ran out, up to 250 ms | nothing more is written |

- **C22.** The numbers are constants in one place, and each has a test. A full table of
  unknown connections does not touch the ones that are up. The port service must stay
  below 64 MiB of memory when all limits for unknown connections are used (measured: 14
  MiB), and its unit has a limit of 256 MiB.

## 3. From the port service to the right account

The port service has no root rights, so it cannot become another user, and it cannot
open the runtime directory of a user (mode 0700). So the account comes to the service:

```
link daemon ── connects ──► /run/vmlab-port/accounts.sock   (owned by vmlab-port, 0666)
                            the kernel names the uid of the caller (SO_PEERCRED)
client ── TLS ──► port service: key → client → account → registered link daemon
                  makes a socket pair, sends one end to the link daemon (SCM_RIGHTS),
                  copies bytes between TLS and its own end
```

- **U1.** The account of a caller is the uid that the kernel gives for the socket. No
  message contains a claim of who somebody is. A user who says to be another one has no
  way to say it.
- **U2.** The administrator allows each account (`vmlab server allow <user>`). Any other
  account can register nothing and pair nothing. The service refuses it at once, reads
  nothing of it and keeps nothing for it, because one user can have many uids. Without this a system account that was
  broken into could make itself a way in from outside. Root can manage, but can neither
  pair nor register.
- **U3.** The list has the uid and the name of an account. When both do not belong
  together any more, because an account was removed and its uid was given to somebody
  else, its clients are refused until the administrator allows the account again. That
  starts with an empty list of clients.
- **U4.** One link daemon for each account. A second one is refused while the first one
  lives. All processes of one account have the same rights, so this protects nothing. It
  makes a mistake visible.
- **U5.** The caller checks the service too: the socket and its directory belong to the
  same account that the kernel names for the other end of the socket, that is not the
  caller's own account, and only root and this account can write there. `/run` belongs to
  root, so no user can put a wrong socket in its place. The service makes the socket
  itself. With socket activation of systemd the kernel would name root.
- **U6.** The messages on this socket are JSON in packets (`SOCK_SEQPACKET`) of at most
  4 KiB, with a version of their own, because an account may have another build of vmlab
  than the service. On a mismatch the message says which one to update. One account gets
  at most 16 connections to it. The table below has the messages.
- **U7.** After the answer byte the service copies bytes and does not look into them.
  It reads no frame, no path and no command, so an error in the protocol code hurts the
  account of the client and nobody else.
- **U8.** The service gives the link daemon the name and the number of the client with
  each connection. The link daemon trusts the service in this.

The messages of version 1. The service speaks first, because the kernel has told it the
caller already. `welcome` and `refused` keep their form in all versions.

| From | Message | When |
|---|---|---|
| Service | `{"welcome":{"lowest":1,"highest":1,"build":"..."}}` | First, to a caller that may ask for something |
| Service | `{"refused":{"code":"...","text":"..."}}` | Last. The text is for the user. The codes: `not-allowed`, `not-root`, `registered`, `too-many`, `version`, `bad-request`, `failed` |
| Caller | `{"version":1,"build":"...","want":"register"}` | To be the link daemon of its account, as long as the socket is open |
| Service | `{"registered":{"account":"alice"}}` | The answer to it |
| Service | `{"connection":{"client":{"number":"<32 digits>","name":"laptop"}}}` | A client has connected. The packet carries one end of the socket pair |
| Root | `{"version":1,"build":"...","want":{"allow":{"user":"alice"}}}` | `vmlab server allow` |
| Service | `{"allowed":{"account":"alice","uid":1000}}` | The answer to it. The list is on disk |
| Root | `{"disallow":{"user":"alice"}}` as `want` | `vmlab server disallow` |
| Service | `{"disallowed":{"account":"alice","uid":1000,"clients":2}}` | The answer to it |
| Caller | `{"pair":{}}` or `{"pair":{"replace":"laptop"}}` as `want` | To open a pairing for its account |
| Service | `{"pairing":{"address":"...","key":"sha256:...","code":"...","seconds":600,"replaced":false}}` | The answer to it: what the command needs, and if an older pairing has ended (A6) |
| Service | `{"paired":{"client":{...}}}` or `{"pairing-ended":{"why":"expired"}}` | The end of the pairing, to a caller that still waits. The other reasons: `replaced`, `cancelled`, `failed` |
| Caller | `"cancel-pairing"` as `want` | `vmlab server pair --cancel` |
| Service | `{"cancelled":{"open":true}}` | The answer to it, and if a pairing was open |
| Caller, root | `"clients"` as `want` | The clients of the account, for root those of all |
| Service | `{"listed":{"number":"...","name":"laptop","account":"alice","connected":true,"paired":1798000000,"last":{"time":1798000000,"address":"192.0.2.7"}}}`, then `"end"` | One packet for each client, because all of them do not fit into one |
| Caller, root | `{"remove":{"client":"laptop"}}` as `want` | A name or a number. For a client of another account the answer is that there is none |
| Service | `{"removed":{...}}` with the same content as `listed` | To the caller, and to the link daemon of the account (K6) |
| Root | `"new-key"` as `want` | `vmlab server new-key` |
| Service | `{"new-key":{"key":"sha256:...","clients":2}}` | The answer to it: the new key is on disk and in use, and how many clients have to pair again |

The service does not wait for the link daemon to take a connection. When about 40 wait
there, more get byte 2 (section 2.2).

**What the service can read: everything.** TLS ends in it, so it sees the traffic of
all users, and it can act as each client towards each registered account. The plan
accepts this (R4). It is the reason for P4, U7, the hardening of the unit in section 10
and the security review. These ways were looked at and not taken:

| Way | Why not |
|---|---|
| The service reads the wanted account from the first packet and passes the TCP socket on, and each account ends TLS itself | The service would read nothing. But it could not recognise the key of the client, as the plan demands, because TLS 1.3 encrypts it. Each stranger would reach the TLS code in a process with the full rights of a user, and neither the limits for unknown connections nor the removal by the administrator would have one place |
| After the handshake the kernel takes over TLS (kTLS), and the socket goes to the account | Needs a kernel module that only root can load, and the service could not cut off a removed client any more |
| A second encryption inside of the first one, from the client to the link daemon | Possible later without a change of the parts. It doubles the work for each byte, and the service would still decide which key belongs to an account |

## 4. Pairing

On the server, in the account of the user:

```
$ vmlab server pair
Run this on your own machine within 10 minutes. It works once.

  vmlab server add 192.0.2.10:8655 --key sha256:<43 characters> --code <26 characters>

Waiting ... paired: "laptop"
```

- **A1.** The code is 128 random bits. The service keeps only its SHA-256, in memory
  only, with the account and the end of the 10 minutes. A restart of the service ends
  all pairings.
- **A2.** Order on the client: check the command, make a key pair and store it, connect,
  compare the key of the server with the fingerprint **inside of the handshake**, and
  only then send the code. A machine that pretends to be the server gets no code.
- **A3.** The pairing message contains the code and a name for the client, by default the
  name of the machine, at most 64 bytes. Section 2.2 has its form. The key that gets
  paired is the one that the client just proved in the handshake. It is not part of the
  message.
- **A4.** The service uses the code up, writes the new client to disk, and then answers
  with the number of the client and the name of the account. When the answer gets lost,
  the client tries to connect with the new key. If that works, it is paired. The client
  connects once after each pairing, so that a version that does not fit shows at once.
- **A5.** A code that is wrong, old, used or taken back gets one and the same answer,
  byte 5. When no pairing is open at all, the handshake fails (C10), and the client prints
  the same text. The connection ends after one try.
- **A6.** One open pairing for each account. A new `vmlab server pair` ends the older
  one of the same account and says so. Pairings of different accounts do not touch each
  other, because the code finds the account.
- **A7.** `vmlab server pair` shows the name of the client that paired, or that the time
  is over. Ctrl-C ends the waiting only. `--cancel` ends the pairing.
- **A8.** A key that is in the list already cannot pair again. The client makes a new
  key pair for each pairing, so one machine that is paired with two accounts has two
  keys, and each key belongs to one account.
- **A9.** `vmlab server pair --replace <client>` gives a client that exists a new key.
  Its number stays, and so its labs keep their state (F4). The old key ends at once. The
  name is the one that the new pairing message has.
- **A10.** The printed address is the one that the administrator set (`vmlab-port
  --address`), else the address of the interface with the default route. A wrong address
  does no harm, because the client checks the key.
- **A11.** Pairing is not possible through a paired client (X3).
- **A12.** The name of the server on the client is the one after `--as`, else the first part
  of the host name that the server gives. It becomes the name of a folder, so it has only
  letters, digits, `-` and `_`. A second pairing with the same account of the same server
  takes the place of the first one there. Any other name that is taken gets a number.

**What an attacker on the network can try**

| Try | Result |
|---|---|
| Listen | Sees addresses, sizes and times. The code and all else is encrypted |
| Pretend to be the server | Has not the key with this fingerprint. The client stops before it sends the code |
| Guess the code | 128 bits, 10 minutes, one try for each connection, and the limits of section 2.7 |
| Block or slow down the pairing | Works, like for any network service. The user pairs again |
| Send a recorded pairing again | A new handshake has new keys, and the code is used up |

Many wrong codes do not end an open pairing. Else a stranger could stop each pairing.

**The command itself is the secret.** Who reads it within the 10 minutes and before its
use can pair in place of the user, for example another account on the client that looks
at the process list. The user then sees a refused code and, on the server, a client with
an unknown name. After its use the command is worth nothing, also in the history of the
shell. The manual tells users to send it only through a way that they trust.

## 5. Keys and lists on disk

**Server**, all in `/var/lib/vmlab-port` (mode 0700, owner `vmlab-port`):

| File | Mode | Content |
|---|---|---|
| `server.key` | 0600 | The private key of the server, made at the first start |
| `clients.json` | 0600 | Allowed accounts with uid and name, and for each client: number, name, account, public key. The time of its pairing, and the time and address of its last connection |

**Client**, in `~/.config/vmlab/servers/` (mode 0700):

| File | Mode | Content |
|---|---|---|
| `<server>/key` | 0600 | The private key for this server |
| `<server>/server.json` | 0600 | Address, public key of the server, name of the account |
| `<server>/served.json` | 0600 | The labs that use files of this client on this server, each with its list (F9) |
| `labs.json` | 0600 | Which lab folder uses which server |
| `paths.json` | 0600 | For each lab folder the paths outside of it that the user accepted, each with its right (F10) |

- **K1.** A private key is made on the machine that uses it and never leaves it. It is in
  no output, no log, no error message and no list of arguments. Its type in the code has
  no `Debug` output that shows it.
- **K2.** A side refuses a key file that somebody else owns or that others can read, and
  says how to repair it.
- **K3.** Lists are written as PRD §3 says for the registry: a temporary file, `fsync`, a
  rename, `fsync` of the directory. A change is on disk before it is confirmed. A list
  that cannot be read stops the service. It does not start with an empty one. Only the time
  and address of the last connection wait, at most one minute: else a client could keep the
  disk busy by connecting again and again.
- **K4.** The keys are not encrypted on disk. Who can read the files of the account can
  act as the client, as with other programs of this kind. The manual says so.

**Change of a key.** The client: `pair --replace` (A9). The server:
`vmlab server new-key`, by the administrator. It ends all connections, and each client
has to pair again, with `--replace` to keep its labs. There is no silent change, because
a client that takes a new key of the server by itself would also take the one of an
attacker.

The new key is on disk before the service uses it. Then the service cuts all connections and
ends all open pairings, whose commands name the old key. A connection that comes up at this
moment under the old key gets byte 2 and tries again. The clients stay in the list, so that
`--replace` finds them. A client sees another key at the address, stops, and says that either
the server has a new key and how to pair again, or that another machine has the address. It
never takes the new key by itself. After `pair --replace` the entry of the server keeps its
name on the client, because it has the same account and the same address, and so the labs
keep their server.

**Removal of a client.** `vmlab server remove <client>`:

- **K5.** The service takes the client from the list, writes the list, and then cuts
  the live connection of this client, all under the one lock that also admits
  connections. So a connection that is just coming up is either cut or refused.
  When the list cannot be written, for example because the disk is full, the client is cut
  and refused all the same, and `remove` reports an error that says what is missing: the
  service tries the write again each minute, and a restart before it works brings the
  client back. The same holds for `disallow`. The review of S0 changed this: with "write
  first" alone, who fills the disk could not be removed.
- **K6.** It tells the link daemon that the client is removed. The link daemon ends the
  commands of this client that end with the connection (W6), makes its folders answer
  with an error at once and not after the usual time, and removes its mount as soon as
  no lab uses it. S0 has the message, and commands, folders and mounts come with S1. A link
  daemon that does not take the message loses its place.
- **K7.** Running machines go on. The answer of `remove` names the labs that use files
  of this client, so that the user can stop them. This comes with S1, which has such labs.
- **K8.** The removal takes away the way in. It does not undo what the client did
  before. After the loss of a machine the user also looks through the list of clients
  and the labs.
- **K9.** `vmlab server disallow <user>` does the same for all clients of an account.

**The log.** The service writes one line to the journal for each pairing, removal,
connection and refusal: time, account, number and name of the client, address. Never a
code, a key or the content of a message. Refusals of unknown keys and of codes that are not
valid are counted and written at most once a minute for each address, and 1,024 addresses
have a line of their own. Names from a client are escaped as PRD
§12 says for output.

## 6. Files of the client

### 6.1 The picture of the client on the server

- **F1.** One FUSE mount for each client, made by the link daemon with `fuser` (the FUSE
  test, section 9), without `allow_other`. It shows the paths of the client as they are: the
  folder `/home/ann/lab` of the client is `<mount>/home/ann/lab`. A folder on the way to
  an allowed one shows only the allowed names and cannot be changed.
- **F2.** The mount is at `~/.local/state/vmlab/clients/<number>/root`. The folder below
  it takes no writes (D15). A mount that is left over after a crash is removed with
  `fusermount3 -uz` before the new one is made. The first `files` or `changes` channel of a
  client makes the mount, and it stays until the client is removed or the link daemon ends.
  An earlier version of this design took it away after 60 s without use. That is gone: the
  link daemon cannot see each lab that is about to use a path in it, and an unused mount
  costs a few threads that wait. When a client is removed, its files give errors at once, and
  the mount goes as soon as no program uses it.
- **F3.** A lab on a server has its root in the mount. Its state directory is not
  `<root>/.vmlab`, but `~/.local/share/vmlab/clients/<number>/labs/<name>-<hash>`, the
  way that `VMLAB_WORK_DIR` has already (`src/paths.rs`). `lab_local_dir` derives it from the
  root alone, so that each process gets the same answer. This also keeps sockets, locks
  and databases on a disk of the server (D14). With `VMLAB_WORK_DIR` on the server it is
  `$VMLAB_WORK_DIR/clients/<number>/labs/<name>-<hash>`. `<hash>` is of the path at the
  client. The text of the root says if a lab is one of a client: nobody has to look into the
  mount for that, which could wait for a client that is away.
- **F4.** So the state of a lab hangs on the number of the client and the path of the
  folder. The number is random and stays the same with a new key (A9).

### 6.2 How a path is resolved

A path in a lab file, a script or a command means the client. On the server a plain
join of strings would be wrong three times: `~` would be the home of the account, an
absolute path or an absolute link would leave the mount, and so would enough `..`.

- **F5.** All code that opens a host path which a user wrote goes through one resolver
  of the lab (`src/client_paths.rs`). For a local lab it does what the code does today. For
  a lab on a server it puts the home folder of the client in for `~`, and walks the path
  itself with the mount as `/`, for absolute paths, for links and for `..`. The result is
  the real path in the mount, as text: absolute, below the mount, without a link and without
  `..`. An earlier version of this design used `openat2` with `RESOLVE_IN_ROOT`. This cannot
  work with F6, because the kernel follows no link in the mount for anybody.
- **F6.** Programs that need a path as text (vmlab-hv, `smbd`, `ffmpeg`) get the path
  that the resolver found. After that, a guest or another program can put a link in the
  place of a part of it. So **no program of the server learns what a link in the mount
  says**: the mount answers each `readlink` with the error `ELOOP`. The kernel sends the same
  request when it follows a link, whatever program asks, and the walk ends with this error. A
  link that comes too late can only make a path useless, and never leads to a file of the
  server. The resolver of vmlab asks with an extended attribute, `system.vmlab_link`, which no
  walk of a path uses.
  - Handing over an open file instead of the path was the other way. It does not fit a
    folder with many files, `smbd` that opens files as a guest asks for them, and a disk that
    vmlab-hv opens again. And each new program would need it again, while this holds for all of
    them.
  - The mount option `nosymfollow` is not enough. The kernel then follows no link, but
    `readlink` still works, and some programs resolve a path themselves with it. `smbd` does so
    with the folder of a share. The option would also need `fusermount3` 3.17.1, which is newer
    than the one of Ubuntu 24.04. Without it each version works.
  - An answer by the number of the process that asks is no way either: vmlab itself opens
    files, and then the kernel would follow a late link for vmlab.
  - The kernel keeps what a link says only when a file system asks for it
    (`FUSE_CACHE_SYMLINKS`), and this one never does.
  - Because the mount has this one attribute, the kernel asks before a write if a file
    has the attribute `security.capability` (D13). The link daemon answers that itself, without
    the client.
  - **Links in a share** work as in a local one. The virtio-fs device of vmlab-hv gets
    `ELOOP` from `readlink`, reads the text of the link from the attribute, and gives it to the
    guest. The guest follows it in its own tree. The device itself follows no link, so the rule
    holds. An earlier version of this design wanted `linkd` to resolve them, but a link in a
    share means the guest and not the client. Through Samba a link is an error for the guest.
  - Tools that put a folder into an image or into a guest follow the links in it, as for a
    local lab. When a folder of a client has links, they get a stand-in: a folder of the
    server with the same names, in which each file is a link to the real path in the mount.
    No content is copied for that.
  - A disk image can name another file as its base in its own header. A template is
    built from a copy of the image on the server, and only when this copy names no base.
  - The reader of WCL resolves the path of an `import` itself, with `readlink`. So vmlab
    puts the real path into the text of the lab file before WCL reads it, for each import that
    leads over a link or is absolute. The rule stays that an import is below the lab folder.
  - The check that the files of a template are below its folder uses the resolver too.
- **F7.** The resolver runs one time, when the lab file is loaded, and changes the paths in
  the typed model. So all code after it works as for a local lab, and each path is a value
  before a machine starts (ADR-0003). `src/config/host_paths.rs` lists each field with a path
  of the host. The client makes its list (F8) from the same function, so that neither side can
  leave one out:

  | Where | Fields |
  |---|---|
  | `vm` | `cdrom`, `floppy`, `m1n1`, `sep_session`, `boot_logo`, `secure_boot_vars`, `media.from`, `disk.from`, `share.host`, `provision`, `playbook` |
  | `container` | `volume.host`, `provision`, `playbook` |
  | `on` | `run` |
  | `template` and its variants | `m1n1`, `sep_session`, `boot_logo`, `secure_boot_vars`, `first_boot`, the `path` of a source, `media.from`, `disk.from`, `provision`, `playbook` |

  Three places are no field and call the resolver themselves: the lab file with its
  imports, the paths that a script names (`copy_to`, `copy_from`, reference pictures,
  recordings), and the script of a run. A lab on a server cannot use all fields yet. Refused
  before anything starts are the share of a macOS guest, a volume with a host folder, and the
  workspace of `@dev`, until S5.
  - The client knows the family of a guest only from the `profile` in the lab file. The server
    looks at the template too, and once more at the start of the machine, because a template
    can be pulled as late as that.
  - A volume with a host folder goes through the `virtiofsd` of the system and not through
    vmlab-hv. That program follows links by the kernel and knows nothing of the attribute of F6,
    so volumes need a card of their own.
  - A folder with the name `~` in the lab folder keeps its whole path in the model. Its short
    form would be read as the home folder of the account on the server.

### 6.3 What the client allows

- **F8.** The client computes the list itself, from the lab file on its own disk, with
  the same code that reads lab files today. The server can ask for the list, but no
  message can make it longer. `up` has to work with this list alone, so it also has the
  templates that are defined beside the lab, with the files that their builds read.

| Entry | Right |
|---|---|
| The folder of the lab file, without its `.vmlab` | read and write |
| Each file that the lab file names: ISO and floppy images, disk images, scripts, handlers, boot files, logos, imports | read |
| Folders of playbooks and the sources of media | read |
| `share` and volumes with a host folder | read, and write unless `readonly` or `read_only` |
| The host folder of a workspace (S5) | read and write |
| Paths given to a command | within the rights above, including accepted paths outside the lab |

  When entries overlap, the longest path decides. So a read-only share in the lab folder
  cannot be written over the connection at all, also not by a script. A path that is named
  two times gets the larger right.

  A right belongs to a place, so nothing that has one of its own may leave its place: a
  path of the list, a hidden folder and each folder above one cannot be renamed, removed or
  replaced over the connection. Else a rename of the folder above a read-only share would
  make the share writable. For the same reason a file that is read-only gets no second name,
  and where such a place is still empty, only a real folder can be made there.

  Links on the way to a named path are part of the list with what they say, because the
  kernel of the server has to follow them. The folders on the way show only the names that
  lead to a path of the list. A path that is not there is not in the list: below the lab
  folder it is covered by that, and outside of it the server gets "no such file".

  vmlab's own folders on the client are never served, also not when an allowed folder
  holds them, for example when the lab folder is the home folder: the config, state, data
  and runtime directories of vmlab, and the whole folder that `VMLAB_WORK_DIR` names, because
  the disks of all labs are in it. Else the
  server could read the keys of section 5 or write its own entry into `paths.json`. They are
  known by device and inode too, so another path to them, such as a second mount or another
  spelling on a Windows drive, does not help. The same holds for the folders above them and
  the links on the way: by another path they cannot be renamed, removed or replaced either,
  and where one of them is not there yet, not even a folder can be made. When one of them is a link, as a `.vmlab` that
  leads to another disk, the folder that it leads to is hidden too. The links on the way to
  them cannot be changed over the connection: else the server could turn a linked `~/.config`
  to a folder of its own, with its own `paths.json`. vmlab does not look for links deeper
  inside of these folders. A lab file that names a path in one of them is an error at the
  command.
- **F9.** The list is made again when the user runs a command for this lab on this
  client, and not when the lab file changes. A running lab keeps the entries that it was
  started with until it is down. The client cannot see when that is. So the list is in
  `served.json` (K3) before the server gets anything of it, a new list of the same lab adds
  to the old one, and the server says with `release` that the lab is down. Each new list has
  a new stamp, and a `release` with an older stamp changes nothing: it came from a run
  before. A list in use keeps the client program and the connection up. A client program
  that starts again goes on with the lists of the last one, and waits for a server that is
  away for as long as it takes. It gives up when the server refuses the channel or does not
  know this client any more. The server also sends `release` for a lab in the list that does
  not run there, such as one whose start has failed.
  - **Who makes the list:** each command that starts a machine or a lab daemon: `up`,
    `pull`, `validate`, `vm start`, `vm restart`, all of `snapshot` and `template build`.
    The file commands in section 8.3 also bring the list, except `record stop` and
    `record status`. `vm start
    <lab>/<vm>` makes it for the lab of the present folder when that has this name. Else it
    takes the folder from `served.json`, which has the name of each lab. For a lab that
    another client has started it makes none, and this client needs none.
  - **When the server releases:** the link daemon asks for the list each 15 s. A lab that has
    had no daemon and no command of this client for 60 s is down. One whose daemon has
    crashed is not: its machines can still run and use the files. The client serves them until
    a command such as `up` or `down` has ended this state. A command counts from the
    moment when the link daemon has read its request. A `down` ends the daemon of the lab,
    and `up` starts it again.
- **F10.** The lab folder can be written from the server, so the server, or a guest with
  a share on it, could write a new path into the lab file and wait for the next `up`. So
  the client serves a path outside of the lab folder only after the user has accepted it.
  - It asks one time for each path, and again when the right grows from read to write. It
    does not matter who changed the lab file or when, so there is no mark that could get
    lost or be passed by.
  - Outside is judged by the real path, after all links. The real path is what gets shown,
    stored and later compared.
  - The answer is on disk in `paths.json` (K3) before the path is served, and outlives the
    client program. A "no", a Ctrl-C or a crash stores nothing. The command stops, and the
    next one asks again.
  - Without a terminal the command stops, lists the paths and names `vmlab server accept`.
    This lists the open paths of the lab in this folder, asks, and stores them. No option
    of `up` or another command accepts paths, because it would stay in scripts and accept
    each later path too.
  - `vmlab server accept <path>...` does it without a terminal. It accepts only the paths
    that it names, so a path that comes into the lab file later still stops the next
    command. A path that the server may change needs `--write` too. There is no option that
    accepts all paths, for the reason above.
  - The client program checks this again when it gets a list and when it starts. To take a
    yes back, delete the path from `paths.json`. This makes no right larger: a path that is
    read-only and lies in an accepted folder with the right to write stays read-only for as
    long as the lab runs.
  - A yes for a folder holds for all that is in it. When the lab file does not name a
    read-only path in it any more, that path has the right of the folder.
  - A path that is not there needs no question, because it is not served (F8). When it is
    there at a later command, that command asks.
  - A command argument grants no access. The client checks it against the lab's
    accepted list and names a refused path before sending the command.
- **F11.** The client enforces the list for each request, and read-only with it. A
  request that is not allowed gets `EACCES`. The server's own view of the list is only
  for good messages.
- **F12.** The file server opens each path below an allowed folder without following a
  link (D12). The content of a link is given as it is, and the resolver of vmlab on the
  server follows it inside of the mount (F5). The kernel there follows none (F6). So a link
  into another allowed folder works, and one that leaves them all is refused. A path of a
  request that has a link before its last name is refused too, because the server asks only
  for paths without one. The client opens each folder of a path from the one before it, and works with what
  it holds open. So a link that is put in the place of a folder during the access leads
  nowhere. The message says to name the real path in the lab
  file. A link in a share is for the guest to follow, in its own tree (F6).
- **F13.** Only normal files, folders and links are served. A socket, a pipe or a device
  is shown, but cannot be opened.
- **F14.** A folder or file that the client cannot read is an error at the server, with
  the error of the client. It is never an empty folder, a short list or an empty file.
  This holds also when reading a list fails in the middle.
- **F15.** New files belong to the user of the client and get the rights that a local
  command would give, with the umask of the command that started the client program. The
  server sees all owners as its own account (D9). Bits for setuid and setgid are not set over
  the connection. Those that a file has already stay when its rights change.

### 6.4 Rules from the test

| Rule | Where it goes |
|---|---|
| D1, D2: change messages, and dropping all after a gap | `changes` channel, section 6.6. S5 uses it for the syncer |
| D3, D4, D8, D10, D11: writes behind, errors of `close` and `fsync`, append, old answers, names of a file | the mount code of the link daemon |
| D5: sessions of the file server, numbers of requests, number of the client's boot | M7 to M9, G6, section 9 |
| D6: limit for the wait, killed programs, sign of life | section 9, link daemon |
| D7 | P1, P2 |
| D9 | F1, F15 |
| D12 | F12 |
| D13: extended attributes "not supported" | the mount code |
| D14 | F3 |
| D15 | F2 |

- **F16.** The client watches only folders that the server has listed. When the system
  allows no more watches, the folders that did not get one fall back to the cache of one
  second that asks at each `open` (D1), the user gets one warning that names the setting
  of the system, and nothing is wrong, only slower. The same holds for folders that
  report nothing, such as the Windows drive in WSL.
  - The client program takes at most half of `fs.inotify.max_user_watches`, for all servers
    together, so that the other programs of the user still get some.
  - Folders that report nothing are known by the kind of their file system: 9p, NFS, SMB,
    FUSE, virtio-fs and the like.
  - The warning comes with the next command for this server, and the log of the client
    program has it too.
  - What is not told: a program at the client that writes through an `mmap` causes a
    message only when it closes the file, or changes it in another way too.
  - What does not help although it is told: when a program at the client writes a file two
    times within one tick of the file system's clock, with the same size, and the server
    reads between the two, the server can keep the first content. Newer kernels have finer
    times for this. To drop the content at each message would also drop what the server has
    written itself.

### 6.5 The messages

This decides O3. A `files` channel is opened by the client as soon as a lab has a list. The
server sends requests, and the client answers.

- **M1.** A message is bytes and not JSON: a number of 8 bytes that the server chooses, one
  byte for the kind, and the fields. Numbers have their lowest byte first. Names on Linux
  need not be text, and each access of a program can become a request.
- **M2.** Each answer has the number of its request. The client works on up to 16 requests
  at a time and keeps no order between them. Who needs an order waits for the answer. A
  request counts until its answer is out. So a server that takes no answers gets no more work
  done, and they do not fill the memory of the client.
- **M3.** The content of a file is no part of a message. It follows the message that has its
  length, at most 1 MiB. A path has at most 4,096 bytes, and is absolute, without empty
  parts, `.` and `..`.
- **M4.** A list of a folder comes with the attributes of each entry, in several answers of
  about 64 KiB, and `listed` ends it. An error in the middle is the answer to the whole
  request (F14).
- **M5.** Small files do not come with the list. The client would read files that nobody
  opens, and the list of a folder with large sources would wait for them. `fetch` gives a
  whole small file in one round trip, and the server can send many of them without waiting.
  So the server decides what it reads ahead, because only it sees what its programs do.
- **M6.** Errors are numbers of Linux. A message that is broken ends the channel and not the
  connection.
- **M7.** An open file has a number that is valid in its session, also on the next channel.
  The client checks the list again for each access to it, so a `release` ends it too.
- **M8.** `begin` is the first request on each channel. It names the session with a random
  number that the link daemon chose for this mount, and the requests of older channels that
  nobody waits for any more. The answer says if the client program still has this session,
  the number of the start of the client's computer, and the limit of W4. The client starts to
  work on a new channel when all requests of the old one are over. When a file was opened by
  a request that is given up, the client closes it.
- **M9.** The head of each request has the oldest number that has no answer yet. Until then
  the client keeps each answer to a request that must not run twice: what makes, removes or
  renames something, an append, and an `open` that may only make a new file. When such a
  request comes again, it gets the same answer again.
- **M10.** The head of each answer has its time by the clock of the client. This clock is a
  number that goes up with each change and each message about one. It starts at the time of
  day in nanoseconds, so it is later than that of the client program before. It decides
  which of two facts is newer, whatever order they arrive in (D10). The change time of the
  file alone cannot do that: two changes within one tick of the file system have the same.
  For the same reason `written` has the version of the file (change time and size) right
  before the change. When it is not the one that the server knows, another program has
  changed the file, and the server drops its content.

| Request | | Fields |
|---|---|---|
| `allowed` | 1 | Nothing. The present lists: for each lab its folder, its stamp, the home folder and the paths with their rights |
| `release` | 2 | Folder and stamp of a lab that is down (F9) |
| `look` | 3 | Path or open file |
| `list`, `read link` | 4, 5 | Path |
| `open` | 6 | Path, how, rights of a new file |
| `read` | 7 | Open file, offset, length |
| `write` | 8 | Open file, offset or the end of the file (D8), length. The content follows |
| `close`, `sync` | 9, 10 | Open file |
| `sync folder` | 11 | Path |
| `fetch` | 12 | Path and the largest size that is wanted |
| `make folder`, `make link`, `add name` | 13, 14, 15 | Path, and rights, target or the present name |
| `remove`, `remove folder` | 16, 17 | Path |
| `rename` | 18 | Both paths, and if a present one is replaced, kept or exchanged |
| `change` | 19 | Path or open file, and size, rights and times |
| `space` | 20 | Path. The size and the free space of its file system |
| `seek` | 21 | Open file, offset, data or hole |
| `begin` | 22 | Session, and the numbers that nobody waits for (M8) |

| Answer | | Content |
|---|---|---|
| `error` | 0 | Number of the error |
| `done` | 1 | Nothing, or the end of the lists of `allowed` |
| `allowed`, `names` | 2, 4 | A part of a list. More answers follow |
| `attributes` | 3 | Kind, rights, size, times, device, inode, links |
| `link` | 5 | What the link says |
| `opened` | 6 | Number of the open file, and its attributes |
| `content` | 7 | Length. The content follows |
| `fetched` | 8 | Attributes, and the length of the content or that the file is larger |
| `space`, `offset` | 9, 10 | Numbers |
| `begun` | 11 | If the session goes on, the number of the start of the computer, the limit of W4 in seconds |
| `listed` | 12 | The end of a list: the era in which the folder is watched, or 0, and the attributes of the folder |
| `written` | 13 | The version before a `write` or a `change` of a file, and the attributes after it |

`src/client_files/message.rs` has each field in its order.

### 6.6 The messages about changes

The client opens a `changes` channel beside the `files` channel. Only the client speaks on
it. A message says what is there now, and not what has happened.

- **N1.** The client watches a folder from before it reads the list, so no change falls
  between the two.
- **N2.** Each run of the watch without a gap is an **era** with a number. After a gap a new
  one begins, no folder is watched in it yet, and the server drops all that it knows. Gaps
  are a new channel, more changes than the kernel of the client keeps, a file system that
  was taken away, and a change of the allowed list. A list with an older era counts as not
  watched.
- **N3.** A folder that was moved is not watched any more, and none below it, because their
  paths are wrong now. The server lists them again. When the moved folder itself was not
  watched, the client cannot say so, and the server drops what it knows of the folders below
  it as soon as it sees the new name. The client finds it out with the next change in one of
  them: it says nothing of this change and lets go of the folder. So the server does not
  learn what happens in a folder that has left the lab.
- **N4.** A file that is written all the time gives one message in 5 ms.
- **N5.** While there is no `changes` channel, what the server knows holds for one second,
  and each `open` asks (D1). The second counts from the question. An answer that took longer
  is still good for the program that waits for it, but for no later one.
- **N6.** The messages end at the mount. FUSE has no way to tell a program that watches a folder
  with inotify, so `smbd` cannot tell a Windows guest of a change at the client. Each access
  finds the change, but an open window of Explorer shows it only after F5. In a local share it
  shows it by itself.

| Message | | Content |
|---|---|---|
| `era` | 1 | Its number, or 0 when the client cannot watch at all |
| `changed` | 2 | Time (M10), folder, name, and what is there now: nothing, the attributes, or not known |
| `unwatched` | 3 | Time, device and inode of a folder that is not watched any more |

### 6.7 What the mount does

- **G1.** The mount keeps what it knows for as long as the messages tell of changes. It
  tells the kernel to drop a name, the attributes or the content when a message says so. The
  kernel also keeps the whole list of a watched folder.
- **G2.** A small file, up to 64 KiB, comes with one request while it is opened. When a
  program opens the files of a folder one after the other, the mount reads the next 32 of
  them before they are asked for. It does that only in a watched folder.
- **G3.** Up to 16 MiB of writes are on the way for all files together. `close`, `fsync`,
  `stat` and a read of the same file wait for those of the file.
- **G4.** An error of a write is reported by each `close` until an `fsync` of the same open
  file has reported it. A `close` alone does not use it up: a program that starts another
  one closes the file there too, and the first program would never hear of the error. The `close`
  of a file that was opened only to read reports nothing. Its `fsync` does.
- **G5.** When a name leads to another file than the kernel thinks, `open` ends with
  `ESTALE`, and the kernel looks the name up again and tries one more time. The mount keeps
  the file that the first try has opened for the second one, for 0.3 s. Else a program at the
  client that replaces a file again and again could let both tries fail.
- **G6.** After a new start of the client's computer, `fsync` and `close` report an error
  for a file with writes that no `fsync` has confirmed (D5). It leaves out what the client
  had for more than 60 s before its last sign of life: that is on the disk, because Linux
  writes after about 30 s. The time that the new start takes does not count.

- **G7.** What a share of a guest needs from the virtio-fs device of vmlab-hv, on top of a
  local folder:
  - A `close` in the guest closes a copy of the file on the server, so it waits for the writes
    that are on the way and gives their error to the program in the guest (G3, G4). Before, the
    device answered it at once.
  - The device makes no copy of the open file for each read and write. The `close` of such a copy
    would wait for all writes each time.
  - For an append it sets `O_APPEND` on the open file, because FUSE learns of an append only from
    that flag. Else a line that a program at the client has just added would be written over.
- **G8.** A write of `smbd` ends when the client has the content, and not before as in G3. Samba
  gives an error of `close` to the guest, but Windows shows it to no program: `CloseHandle`
  says that all went well, and so does `CopyFile`. A write that was lost after a long cut
  would look finished. So the error has to come from the write itself. The mount knows `smbd` by
  the name of the process that opens the file. The option `sync always` of Samba was the other
  way. It waits for the disk of the client at each write, and this needs only the client. A share of
  a Windows guest with `transport = "virtiofs"` does not have this rule: there a write that
  no `fsync` has confirmed can get lost in a long cut without an error.

The speed of all this over the real connection is in [s1-files.md](s1-files.md), and that of a
share in a guest in [s2-shares.md](s2-shares.md).

### 6.8 Port forwards

A forward of a lab that a client has started opens on that client. A lab that runs on the
server itself has its forwards there, as before.

- **PF1.** The server opens no port. The lab daemon listens on a private socket for each
  forward, `ports/<number>` in the runtime directory of the lab, mode 0700, and passes each
  connection into the segment as it does for a port. The number is random and has 64 bits.
  The name in the `OPEN` of a `forward` channel is `lab/number`, so it leads to a forward
  and to nothing else on the server.
- **PF2.** The client opens one `ports` channel. Over it the server sends the whole list of
  its labs and their forwards each time that something changes, and the client sends the
  whole list of the ports with their state: open with this number, or closed with a reason.
  Both lists are JSON messages. The client closes what is not in the list. So the first list
  on a new channel waits until each lab daemon has given its forwards or is found to be gone,
  5 s at most. Else each cut would close the ports for a moment.
- **PF3.** The client decides what may open. It is what the lab file on its own disk asks
  for (F8), and `127.0.0.1` with a free port or one from 1024 on, because a script can open a
  forward too and only the server knows that. All else gets a refusal, such as a port for
  the whole network that the lab file does not name. A lab that this client does not serve
  gets no port, and one lab gets at most 256.
- **PF4.** The client program keeps the ports open after the command has ended and over a
  cut. They close when the machine stops or the lab is down, as local ones do. A free port
  gets its number again when the machine starts, and after a new start of the client
  program: the lab daemon holds it.
- **PF5.** A port that something else has does not stop the lab. The client tries again each
  5 s, and opens it when it is free. `up` and `vm start` warn before the lab starts. `up`
  waits up to 10 s for the answer of the client and names each port that is closed, and so do
  `vmlab port`, `vmlab status` and the event `forward.skipped`.
- **PF6.** A TCP connection is one `forward` channel. When the connection to the server is
  lost, the program at the client gets a reset and not an end, because an end would look as
  if all had come. For UDP each peer has a channel, and each datagram has its length before
  it, 2 bytes with the lowest first. A peer that is silent for 60 s is forgotten. When more
  than 64 datagrams wait, new ones are dropped. A datagram is never lost on the way
  between client and server, so it can come late instead.
- **PF7.** One connection to a server has at most 512 forwarded connections and peers, half
  of its channels (section 2.7), so that commands, files and consoles always find one. The
  limits of a forward in PRD §9.8 hold too.
- **PF8.** A connection to an open port while the server is away waits for the end of the
  try to connect that runs or that it starts (W2), and is closed when that one fails.
- **PF9.** In WSL with the NAT mode Windows says nothing when one of its programs has the
  port (WS7). After it has opened a TCP port, the client asks through Windows, with
  `curl.exe` and a random word, who answers. When it is another program, the port is closed
  again with this reason, and tried again each 30 s. When nobody answers, the port stays
  open and the log has a warning. In the mirrored mode a taken port is an error already.
  Windows passes only TCP on to WSL in the NAT mode.

The speed is in [s3-ports.md](s3-ports.md).

## 6a. The console in the native viewer

The rules are V1 to V12 of [t2-console.md](t2-console.md). The measured times are in
[s4-console.md](s4-console.md).

- **I1.** The native viewer is the one for local machines, and it does not know that a machine is
  on a server. It reads a `display.sock` with pictures in shared
  memory. On the server the link daemon is such a reader of the machine, so it needs no
  graphics card. On the client the hidden command `__vncbridge --native` serves a socket of
  the same kind, in a private folder, and starts the viewer at it. This helper ends with the
  window.
- **I2.** For each window the helper opens one `picture` and one `input` channel. The server
  opens only the socket of the machine that the name means.
- **I3.** The cursor goes back on `input` and not on `picture`, so it never waits for a large
  picture. The viewer draws it on the client.

A number has its lowest byte first. The first byte of each message is its kind.

`picture`:

| From | Kind | Content |
|---|---|---|
| Client | 1 start | The codecs that the client has, 4 bytes, one bit each. The first message, and it comes one time |
| Client | 2 shown | The number of the last picture that the viewer has shown, 8 bytes. Pictures count from 1 |
| Server | 1 start | The codecs that both have, 4 bytes. The first message |
| Server | 2 size | Width and height, 4 bytes each. All pixels are black then |
| Server | 3 blocks | For each block its column and row, 2 bytes each, the length of its data, 4 bytes, and the data |
| Server | 4 area | Kept for an area with a codec (V6). Nobody sends it, and a client that gets it ends the channel |
| Server | 5 end | The picture is complete. The flags of the picture in the display protocol, 2 bytes |

- **I4.** A block has 64x64 pixels, or less at the right and the lower edge. Its data is one
  zstd frame with 4 bytes for a pixel: blue, green, red and a byte without a meaning. A block
  has nothing from another one, so several threads can work on one picture.
- **I5.** The blocks of one message come in the order of rows and then columns, and each at most
  one time. The messages of a picture can come in any order, because several threads pack.
  Before the client unpacks a block, it checks that its place is in the picture and after the
  last one of the message, and that the frame says exactly the size of this place (V12).
  Anything else ends the channel.
- **I6.** The server compares with what it has sent last, and only where the machine says that
  something changed. While two pictures are not shown, it only notes where changes were. It then
  sends the newest picture and none of those between (V2).
- **I7.** No codec exists yet, so both sides say 0. A later card can add one without a change
  for a side that does not have it.

`input`:

| From | Kind | Content |
|---|---|---|
| Both | 1 plain | One message of the display protocol of vmlab-hv |
| Server | 2 packed | The same as one zstd frame, for a cursor image of more than 4 KiB |

- **I8.** The client may send keys, the pointer, buttons, the wheel and a wish for a size. The server
  may send the image and the state of the cursor and the lights of the keyboard. Any other
  message ends the channel.
- **I9.** When the `input` channel ends, vmlab-hv lets go of all keys and buttons that are
  down, as it does for a viewer on the same computer.
- **I10.** While the server is away the window is black, and its title says `waiting for display`. The
  viewer does the same on this computer while a machine starts again. Before, the title kept the
  state from before the cut, so the user could not see that nothing reaches the machine.
- **I11.** The release chord together with the right button opens a menu in the window, with
  Ctrl+Alt+Delete, Alt+Tab, Alt+F4, the Windows key and Windows+Tab (V8). The viewer draws it, so
  it is there for each machine and each desktop. The title says `keyboard grabbed` only when the
  viewer has the grab, and in WSL it does not try, because Windows takes the keys first (L3).
- **I14.** In WSL the window is one of X11. The viewer draws with Vulkan when that has a graphics
  card, and otherwise over X11 with shared memory (V7). When Vulkan fails later, the same window is
  drawn the other way. `VMLAB_VIEWER_DRAW` chooses by hand, and `viewer.log` in the state directory
  says which way is used and why ([s4-wsl.md](s4-wsl.md)).

`clipboard`:

| From | Kind | Content |
|---|---|---|
| Client | 1 get | Nothing. The server answers with a text |
| Both | 2 text | A part of a text in UTF-8, of at most 256 KiB. It can end inside of a character |
| Both | 3 end | The text is complete. A server that got a text answers with this message |
| Server | 4 failed | Why there is no other answer |

- **I12.** The viewer asks the lab daemon for the clipboard of a machine. For a machine on a server
  the helper serves a socket with only these two requests, for only this machine, and
  passes each request through a channel of its own. The link daemon asks the lab
  daemon there. So the directions, the focus and the limits are those of a local machine
  (V9), and without `--clipboard` the socket is not there.
- **I13.** Only the client opens the channel, so a server cannot ask for the clipboard of the user.
  `"clipboard": false` in the `server.json` of a server turns it off (K3). The client program
  looks at it for each request, so it also holds for a window that is open.

`sound` and `microphone`:

| From | Kind | Content |
|---|---|---|
| Both | 1 plain | One message of the display protocol of vmlab-hv |
| Both | 2 packed | The same as one zstd frame, when that is shorter |

- **I14.** The first message comes from the server and is the `Hello` of vmlab-hv, with what the
  machine has. On `sound` only pieces of sound follow, from the server. On `microphone` the
  server says in which form the guest records, or that it does not, and the client sends
  pieces in that form. Any other message ends the channel. So the viewer reads the same as from
  vmlab-hv, on a second socket that the helper has for it (`--sound`), with a connection for
  the sound and another one for the microphone.
- **I15.** The link daemon takes the sound at the `display.sock` of the machine, with the same
  capability as a recording (PRD §11.1). Each of them gets all of it, so both work at the
  same time. vmlab-hv also plays at the sound server of its own computer, if there is one.
- **I16.** There is no codec (V11). Without one the sound of a machine is 1.5 Mbit/s. zstd makes
  silence 24 times smaller, and does nothing for other sound. The numbers and the licences are
  in [s4-sound.md](s4-sound.md). A piece has the length that the sound card of the guest
  plays at once, some milliseconds, and nothing waits for a second piece.
- **I17.** Two clocks are never the same: that of the server, at which the guest plays, and that
  of the sound card of the client. The viewer holds 10 ms of sound back, and changes the speed
  of what it plays by at most 0.2 %, slowly, so that this part stays the same. So no
  delay grows, and nothing is left out or played twice. When pieces come too late, the
  part that it holds back grows with each of them, up to 250 ms, and gets smaller again after 5 minutes
  without one. More than that is cut out, with a crossfade of 5 ms. vmlab-hv
  does the same for the microphone, in the other direction.
  A sound server that takes much at once, as that of WSLg does, has up to 250 ms of its own.
- **I18.** A machine has a microphone only when its lab file says so (`microphone = true`). The
  window of the viewer has it off at first. Its menu (I11) turns it on, for this window and until
  it is closed or turned off there, and the title then begins with `[microphone on]` (V10). Only after that the
  viewer makes the connection for it, and only the client opens the channel, so a
  server cannot ask for it. The sound server of the client records only while the guest
  does, and the title says that too. `"microphone": false` in the `server.json` of a server
  refuses each new channel (K3).
- **I19.** While a client gives its microphone, the guest does not hear one of the server. One
  window at a time can do that, and another one says that it is not connected.

## 7. Two clients and one lab

- **F17.** A lab runs from the client that started it. Its root is in the mount of that
  client.
- **F18.** From another client of the same user the lab is reached by its name:
  `vmlab lab list`, `vmlab lab info <lab>`, `lab stop`, `lab destroy`, and each command
  that takes `[lab/]machine`. The lab name is unique for the account (ADR-0011).
- **F19.** The same lab file in a folder of the second client is another root. Commands
  there get the usual message about a taken name, which then names the client and its
  folder and not the path of the mount.
- **F20.** Commands that work by name and do not need the lab file must work while the
  client of the lab is away: list, status, stop, console, `exec`. They do not open the
  root of the lab. S1 tests this with the client switched off.

## 8. Commands

### 8.1 The server setting

- **X1.** The server of a command is, first match wins: `--server <name>`,
  `VMLAB_SERVER`, the server that was chosen for this lab folder with
  `vmlab server use <name>`. Without one the command runs locally, and no code of server
  mode runs. An empty value means local. There is no setting for all labs, so no command
  goes to a server by surprise.

| On the server | | On the client | |
|---|---|---|---|
| `server install`, `uninstall` | administrator | `server add` | the printed command |
| `server allow`, `disallow` | administrator | `server list` | known servers and their state |
| `server new-key` | administrator | `server use <name>` | choose for this lab, `--local` takes it back |
| `server pair` | user | `server forget <name>` | delete the key and the entry here |
| | | `server accept` | accept outside paths of this lab, or only the named ones (F10) |
| `server clients`, `remove` | user, or administrator for all | | |
| `server status` | both | | |

### 8.2 How a command runs

1. The CLI parses its arguments and checks each host path for the required read or
   write access under F8 and F10. It takes `--server` out of the list. The link daemon refuses
   a list that still has it, so a server never passes a command on to another one.
2. It sends over a `command` channel: the arguments as a list, the current folder, the
   lab instance that it found (PRD §3.2, the client can see the git worktree and the
   server cannot), whether input, output and errors are terminals, the size of the
   window, and the allowed variables.
3. The link daemon reads the list with the parser of its own build, and looks up the
   command in its table of rules (X2).
4. It starts its own `vmlab` program and gives it this list on a pipe, with the folder of
   the lab in the mount. The current folder of the program is `/`: a process whose folder is
   in the mount would keep it busy, and to go there would wait for a client that is away
   (P2, F20). With a terminal it gives it a pseudo-terminal.
5. Input, output, errors, window size, signals and the exit code go over the channel.

- **X2.** The table is one `match` over all commands of the CLI, without a default
  branch. A new command does not compile until somebody has decided: run on the server,
  run on the client, or refuse with a reason. Not decided for a step means refused: "`x`
  does not work with a server yet." Refused for good means: "`x` does not work with a
  server.", with the reason and what to do instead. Section 8.4 has the whole list.
- **X3.** Refused for good over the connection: all of `vmlab server`, and the hidden
  commands of the daemons. So a client cannot pair another machine or remove one, and a
  stolen client that is removed has left no second key by this way.
- **X4.** The environment on the server is that of the account. From the client come only
  `TERM`, `COLORTERM`, `NO_COLOR`, `LANG`, `LC_ALL` and `VMLAB_DEV_MACHINE`, with a limit
  of 256 bytes each, and the link daemon checks this list itself.
- **X5.** The host config, guest profiles and registry logins belong to the server
  account. Its supervisor uses the server's store selection (ADR-0024).
  Members of `vmlab` share `/var/lib/vmlab/templates` and must trust each
  other with their guests. Private templates and first-boot script approvals
  stay with the account. A client sees the same templates as a local session.

- **X6.** The words are not in the arguments of the program on the server, because each
  account there can read the process list, and `exec --password` has a password in them. The
  link daemon starts `vmlab __command` and writes one line of JSON to its standard input:
  the words, the name of the lab and its folder, the current directory on the client
  and the path of the pseudo-terminal. The input of the command follows
  that line. On the client the words are in the process list, as with a local command.
- **X7.** A name of a lab or of a machine in the words has to be made of DNS labels, with at
  most one `/`. Names become parts of paths, and the link daemon refuses any other word at
  these places.
- **X8.** `shell` and `container shell` read the keys of the client: the terminal of the client passes each one
  on, and the pseudo-terminal does what a terminal does, also with Ctrl-C.
  `template login --password-stdin` and `clipboard set` without a text read their input to
  its end. On the server it is always a pipe, because a line in a terminal has a limit. They
  end with the connection and never see an end of the input then: half of a password or of a
  text would be taken for all of it. The other commands leave the standard input of the client
  alone, because it can belong to a loop of the shell. For them the terminal of the client does its
  work, and the pseudo-terminal changes nothing. Ctrl-C goes over as message 4 and becomes
  `SIGINT` for the command.
- **X9.** Output for a terminal of the client passes a filter that lets only colours and
  styles through, and shows other control characters as text, as PRD §12 says for output
  (H8). `shell` and `container shell` are the exception, because the programs in the guest have to steer the
  terminal, as they do today.

**Which lab a command means.** The client finds the lab by its folder, as today. It sends
the folder and the name, with the instance: the client can see the git worktree and the
server cannot. The server makes the root of F3 from the folder. A name that is no DNS label
is refused, and so is a folder that is no plain absolute path. The commands with a "no" in the
column "Files" of section 8.4 need no file of the client, so they work while no list
is there (F20). One thing differs from a local command: those that ask a machine, such as `exec`
and `shell`, say so in a lab that does not run, and do not start its daemon.

**Messages.** A path in the mount means nothing to the user. Before output goes to a client,
a path in its mount becomes the path that it has there, and one of another client gets the
name of that client before it (F19).

**Refused:** a lab in a linked git worktree whose main checkout is frozen (O5). The client
says so before it asks for paths or sends anything.

**Why this is no general shell.** The client sends a list of arguments and never a
command line. The link daemon starts one fixed program, its own `vmlab`, without a shell
between, and only with commands of the table. No field of the message names a program, a
library, a folder outside of the mount or another variable.

**What it still can do, by design.** `exec`, `shell`, provisions, playbooks and handlers
run code in the guests. Scripts of a lab run in the lab daemon on the server, against the
API of PRD §10. A lab can use the network, the processors, the memory and the disk of the
server. So a paired client is to be trusted like the account itself. The table of
commands makes the way in narrow and clear. It is no wall against a client that is
paired and hostile.

### 8.3 Host paths and results (S3, unfinished)

The path of a command starts in the client's current directory. An absolute path starts at
the client's root. The script itself starts at the lab root. F5 resolves these paths within
the mount. F8 still hides the client's own state. Passing a path gives no extra access.
The plan allows only the lab and the paths it names. Also, a recording can outlive its
command, so a right that ended when the command returned would end too soon. Use a writable
folder of the lab or an accepted writable share for results. A named lab must be served by
this client for commands needing its files.

| Command or Jarrah method | Server mode |
|---|---|
| `cp` | Reads a client file or tree for a push. Writes a client file for a pull. The guest operand keeps its own spelling. |
| `vm screenshot`, `vm find-image` | Write the PNG or read the reference on the client. |
| `template export` | Writes the archive on the client. |
| `worktree export` | Refused until a client lab can create or import a freeze. |
| `script` | Reads the script from the client. Log output returns on the command channel. |
| `record start`, `stop`, `status`, and `--record` on `up`, `vm start`, `vm restart`, `script` | Deliver video and optional timeline to the client. Report client paths. |
| `copy_to`, `find_image`, `wait_for_image`, `wait_for_image_opts`, `wait_for_any` | Read relative to the script. Bundled template references stay beside their script. |
| `copy_from`, `screenshot` | Write relative to the client script directory. For a bundled script write relative to the client lab root. |
| `record`, `Recording.path`, `Recording.stop` | Resolve against the client lab root and return client paths. Recording a template build is refused. |
| `jrhi`, `wscripti`, `server accept` | Run on the client. |
| `template build` | Reads the client lab definition. An explicit `--file` is refused (section 8.4). |
| `template import` | Reads the archive on the client. |
| `debug dump` | Writes a new file on the client. |
| `machine install-display` and `install-window-driver` with `--package` | Read the package on the client. |
| `playbook check` and `apply` with `--playbook` | The path names a playbook of the lab file. It can be written as there or as `playbook list` shows it. |
| `worktree import`, `lab move --from`, `dev sync diff` and `resolve` | Refused (section 8.4). |

**Default results (O4).** The client lab has `vmlab-results/screenshots/` and
`vmlab-results/recordings/` for unnamed results. They use the usual timestamped names.
Commands without a server keep their local defaults. Files are made by the client account
with its umask. A timeline is private to that account.

**A recording over a break.** The lab daemon runs the encoder in a private directory
beside the mount, with the same 8 GiB video limit and trailer allowance as PRD §11.1.
The sound track is part of that file. When the encoder ends, the daemon copies each
finished file to a temporary file on the client, syncs and renames it. The video goes
last. A failed delivery is reported and left with its destination on the server.
On each idle check while connected, including after a restart, the link daemon starts
a separate delivery process for pending files so it never touches its own mount (P2).
Only the lab awaiting delivery stays served for that reason. A folder that has become
unwritable must be made writable again. A malformed queue entry is skipped independently.

Each client has eight recording slots, including live recordings and pending deliveries.
This bounds video storage at eight 8 GiB files plus trailers and separate timelines.
A full queue refuses new recordings. Completed files wait for delivery without expiry.
When an encoder reports failure, any nonempty video goes to a distinct
`name.partial<id>.mp4` or `.webm` path and the command still reports failure.
After a daemon crash, staging directories without a delivery manifest expire after
24 hours. Cleanup runs on connection checks and before a new recording and skips
directories locked by a running daemon.

### 8.4 The place of each command

This is the table of X2, after S3. "Files" says whether the client makes the list of F9 first.
"Cut" says what a lost connection does: the command goes on at the server, or it ends (W6). The
output, the errors and the exit code are those of the command on the server.

| Command | Files | Cut |
|---|---|---|
| `up`, `pull` | yes | goes on |
| `down`, `destroy` | no | goes on |
| `status`, `logs`, `port`, `console` | no | ends |
| `validate`, `script`, `cp`, `dns` | yes | ends |
| `exec`, `container exec` | no | ends, and the program in the guest goes on |
| `shell`, `container shell` | no | ends |
| `tail`, `eventlog`, `osinfo` | no | ends |
| `vm start`, `restart`, `destroy`, and the same of `container` | yes | goes on |
| `vm stop`, `container stop` | no | goes on |
| `vm balloon`, `sendkeys`, `mouse-move`, `click`, `drag` | no | goes on |
| `vm ip`, `vm ocr`, `container ip` | no | ends |
| `vm screenshot`, `vm find-image`, `container logs` | yes | ends |
| `machine capabilities` | yes | ends |
| `machine stats` | no | ends |
| `machine repair-agent` | no | goes on |
| `machine install-display`, `install-window-driver` | yes | goes on |
| `clipboard get`, and `clipboard set` that reads its input | no | ends |
| `clipboard set` with a text | no | goes on |
| `snapshot create`, `restore`, `delete` | yes | goes on |
| `snapshot list` | yes | ends |
| `record start` | yes | goes on |
| `record stop` | no | goes on |
| `record status` | no | ends |
| `playbook list` | yes | ends |
| `playbook check`, `apply` | yes | goes on |
| `lab list`, `lab info` | no | ends |
| `lab stop`, `lab destroy` | no | goes on |
| `lab restart` | yes | goes on |
| `debug status`, `read`, `search`, `registers` without a value | no | ends |
| `debug dump` | yes | ends |
| the rest of `debug`, except `gdb` | no | goes on |
| `usb list` | no | ends |
| `usb attach`, `usb detach` | no | goes on |
| `doctor` | yes, in a lab folder | ends |
| `fastpath` | no | ends |
| `template build`, `import`, and `stop` without `--arch` | yes | goes on |
| `template export` | yes | ends |
| `template list`, `status`, `search`, `registry list`, and `login --password-stdin` | no | ends |
| `template rm`, `clean`, `pull`, `push`, `login` with `--password`, `stop` with `--arch`, `registry add`, `registry remove` | no | goes on |

`container logs`, `dns`, `playbook list` and `machine capabilities` ask for the files because they
work on a lab that is down, as they do locally. Its daemon starts for them and reads the lab file.

**Which machine.** `doctor`, `fastpath`, `usb list` and `usb attach` are about the devices and tools
of a host. With a server they mean the server: that is where the machines run, and USB devices of
the client are not planned (PRD §23.7). The client says so in one line on its standard error, with
the name of the server, before the output of the command. So JSON on the standard output stays
clean. `doctor` was a command of the client before. It then checked a machine that runs no lab.

**The store.** All of `template` is about the stores visible to the server account and its own logins
(X5). `template push` links the package to the git repository around the folder. Only the client
has that, so it looks for the link and sends it as `--source`.

**Run on the client:** `jrhi`, `wscripti`, `server`, and the hidden commands of the daemons (X3).

**Refused for good:**

| Command | Why | Instead |
|---|---|---|
| `debug gdb` | It opens a port for a debugger, and the server opens none for a client (PF1). | Run it and the debugger on the server. |
| `lab move` | The state of a lab hangs on the client and the path of its folder (F4). | Run the lab from its folder, or destroy it there and start it from the new one. |
| `template build --file` | The client makes its list from the `vmlab.wcl` of a folder (F8, F10). Another file could name any path, and no question would have been asked for it. | Import the file in the `vmlab.wcl` of its folder and build without `--file`. |

**Not yet:** `worktree` waits for labs of a client that can make a freeze (O5), and `app`
and `dev` for S5.

## 9. When the connection is lost

- **W1.** A side that received nothing for 2 s sends `PING`, and again each 2 s. A side that
  received nothing for 6 s takes the connection as dead and closes it. A side that stood
  still itself, for example in a suspended machine, asks once more before it does so,
  because the bytes of the other side may wait in its socket.
- **W2.** In the first 30 s after the loss a try to connect is given up after 2 s, and the
  next one starts 0.5 s later. So a network that is back within about 17 s is found before
  the 20 s of W4 are over. After that the waits are 2, 4, 8, 16 and then 30 s, each with a
  random part. A command that starts causes a try at once. The client goes on as long as a command
  or a lab on the server needs it. It stops after "not known" (C10) and after a version
  that does not fit, because waiting does not help there.
- **W3.** The session number in the hello says if it is the same client program as
  before. The same key with a new connection replaces the old connection, which is often
  a dead one that the server has not noticed. When two session numbers replace each other
  again and again, because a machine was copied, the link daemon ends the new connection
  with `BYE`, "key used twice". It counts the times that a session number comes back after
  another one, and does this at the third within 60 s. The client then says that one of the two has to pair again,
  and stops trying.

| What | During the loss | When the client is back | When it does not come back |
|---|---|---|---|
| Running machines | go on | | go on |
| A file access that waits | waits | is sent again and goes on, nothing runs twice (D5) | ends with `EIO` 20 s after the loss |
| A new file access after the 20 s | `EIO` at once | works again | `EIO` |
| Files open in the server | stay open | go on, also after a new start of the client program when inode and creation time are the same (D5) | stay open until the program closes them |
| Writes that were not confirmed | wait | are sent again | are dropped, and `close` and `fsync` report the error (D4) |
| The mount | stays | stays | stays, and gives `EIO` (F2) |
| `exec` | the command ends on both sides. Its program goes on in the guest until it ends or `--timeout` is over | the user looks in the guest before running it again | |
| `shell`, `logs` and other commands that only show something | end on both sides | the user starts them again | |
| `console` with a VNC viewer | the picture ends. A port that `console --tcp` holds stays open | the viewer connects again | |
| `up`, `down`, `destroy`, snapshots, pulls, template builds | go on at the server, the command on the client ends | `vmlab status` and `vmlab logs` show the result | `up` stops at the first file that it cannot read, with the name of the client and of the file. `vmlab logs` keeps this message as `client.files_lost` |
| Port forwards on the client | the port stays open, its connections end with a reset (PF6) | new connections work, on the same port | the port stays open until the client program ends |
| `console` with the native viewer | the window stays, is black and says in its title that it waits | shows the picture again. When the machine is down for 5 s, the window closes | the window waits until the user closes it |

- **W4.** The 20 s count from the last byte that came from the client, or from the mount when
  the client has never opened its `files` channel. The FUSE test
  tried this limit: the longest wait was 21 s. It is below the 60 s after which Windows by
  default gives up a request to a share. The user can change it for each server, with
  `"file_wait": <seconds>` in its `server.json` (K3) on the client. The least is 8 s, because
  a dead connection is found after 6 s.
  vmlab-hv has 180 s to start. When its machine uses a file of a client, that limit is 10
  minutes, because each access can wait for the 20 s, or for longer when the user set
  `file_wait` higher. When the file stays away, vmlab-hv ends with the
  error of the mount, and `up` names the file.
- **W5.** A write that ended with an error may have reached the client or not, as on a
  local disk that fails. The server never sends it again later.
- **W6.** Each command in the table of X2 is one of two kinds: it ends with the
  connection, or it runs to its end. The first kind gets `SIGHUP`, and `SIGKILL` after
  10 s. The message on the client says which one it was: "The connection to the server
  "home" was lost. `down` goes on there. See it with `vmlab --server home status`." When the
  server had not said yet that the command runs, the message says that it may run.
  The commands that end with the connection include `status`, `shell`, `logs`, `console`,
  `lab list`, `lab info`, `snapshot list`, `cp`, `script`, `vm screenshot`, `vm find-image`,
  `template export` and `record status`. `exec` ends with the connection too, but its program goes on in the
  guest until it ends or `--timeout` is over, because the lab daemon does not end it when
  the caller goes away. Ctrl-C does the same, also without a server. So the message of
  `exec` says that the program may go on, and to look before running it again. The others of
  S1 change something and run to their end.
- **W7.** The link daemon answers waiting calls of killed programs itself (D6), so
  `kill -9` works during the loss.
- **W8.** After a restart of the link daemon the mount is new. Programs that had files
  open in the old one get errors until they open them again, and a machine with a shared
  folder must be started again, with `vm stop` and then `up`. The link daemon must be small and
  seldom change for this reason, and an update of vmlab does not restart it while a lab uses it.
  - The new program takes the place of the old one on the disk, and the link daemon goes on with
    the old one. A guest notices nothing. `vmlab server pair` writes the units again when they
    have changed. When a lab of a client has a daemon then, it does not restart the link daemon,
    and says which labs to stop and how to restart it.
  - After a restart, each access of the guest to the old mount ends at once with `ENOTCONN`
    ("Transport endpoint is not connected"). Each write that the guest had seen end well is at the
    client.
- **W9.** An update of vmlab on the client replaces the client program at the next
  command. The files are opened again by D5.
- **W10.** A restart of the port service is a loss for all its connections. The link
  daemons register again and the clients connect again by themselves. The service cuts
  connections without a message, because it does not speak the protocol of the frames
  (U7). A client that was removed learns it when it connects again (C10).

## 10. Start with the machine

The server needs systemd, `/dev/fuse` and `fusermount3` (package `fuse3`), and
`vmlab server install` checks them.

| Unit | Kind | Runs |
|---|---|---|
| `vmlab-port.service` | system, `User=vmlab-port` | `/usr/local/libexec/vmlab-port` |
| `vmlab-link.service` | user | `vmlab __linkd`, started again after a failure |
| `vmlab-daemon.service` | user, one shot | `vmlab daemon start` |

- **B1.** `vmlab` is installed into the home of a user, and a system service must not run
  a program that a user can change. So `server install` copies `vmlab-port` to
  `/usr/local/libexec`, owned by root, and refuses a target that others can write to, also
  when the copy is there already. An
  update of vmlab does not update this copy. `server status` says when it is another one than
  the one beside `vmlab`, and `server install` run again replaces it. That run keeps the
  port and the address of the unit, and does nothing when all is in place. vmlab replaces
  only units with its own first line, and uses an account `vmlab-port` only when it made it,
  which it sees by the comment of the account.
- **B2.** The system unit has: `StateDirectory` (0700) and `RuntimeDirectory` (0755),
  `NoNewPrivileges`, an empty set of capabilities, `ProtectSystem=strict`, `ProtectHome`,
  `PrivateTmp`, `PrivateDevices`, `RestrictAddressFamilies` for IPv4, IPv6 and unix, the
  system calls of `@system-service` without those of `@privileged` and `@resources`, and
  only the native ones, `ProtectProc=invisible`, all other `Protect...` and `Restrict...`
  options that the service does not need, `MemoryDenyWriteExecute`, `LimitCORE=0` because a
  memory dump has the key and the traffic of all users, `MemoryMax=256M`, and
  `LimitNOFILE=65536`. That limit
  is higher than the service needs for its own files: the kernel also counts the
  descriptors that link daemons have not taken yet, for all accounts together.
  `uninstall` runs as root and names the allowed accounts from the list of the service. It
  follows no link there and reads only a plain file of a limited size (H10).
- **B3.** The user unit of the link daemon must have none of these. `NoNewPrivileges`
  breaks the setuid bit of `fusermount3`, and options with a file system of their own hide
  the mount from the supervisor and the lab daemons.
  Both units of a user have the `PATH` and the folders of vmlab from the shell that ran
  `pair` (`XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_STATE_HOME`, `VMLAB_WORK_DIR`), because
  a unit does not get them. A later `pair` from a shell with other values does not change
  them, because a new start of the link daemon ends the work of all clients. To change
  them, the user runs `vmlab server uninstall` and then `pair` again.
  The units go where the systemd of the account looks. When `XDG_CONFIG_HOME` is set only
  in the shell, that is `~/.config/systemd/user`.
  Where vmlab is installed for the whole machine, its unit for the supervisor takes the place
  of the one in the home ([A7](../machine-install/DESIGN.md)).
- **B4.** The supervisor keeps its way to start. `vmlab daemon start` puts it into its
  own scope (PRD §3.1), so a stop of the unit does not stop labs. Commands that the link
  daemon starts do the same when they have to start a supervisor.
- **B5.** The user units need an account that runs without a login (`loginctl
  enable-linger`). Machines do not start by themselves after a restart of the server, as
  today.

**Steps of the administrator**

1. Install `fuse3`, and vmlab in the own account.
2. `sudo "$(command -v vmlab)" server install`, because the program is in the own home and
   not in the path of root. It prints each file, account and unit before it makes them, and
   asks. `--address` sets the address that `pair` prints, `--port` the port.
3. Open TCP port 8655 in the firewall, only for the network of the clients. vmlab changes
   no firewall.
4. For each user, with the same `sudo`: `vmlab server allow <user>`. It allows the account
   and turns on its start without a login.

The user then runs `vmlab server pair`. The first time it writes the two user units into
the user's own home, with the path of the user's own `vmlab`, and starts them.

`vmlab server uninstall`, with the same `sudo`, stops the service, takes away what
`install` made, and asks before it deletes the key and the list of clients. It names the
accounts of the list that start without a login, and leaves that setting, because others
may use it. The account `vmlab-port` stays as long as the key and the list do: another
account could get its uid, and the key with it.

A user who runs `vmlab server uninstall` without root rights stops and deletes the two
units of the own account. Without this nothing took them back.

## 11. Without server mode

- **B6.** Without `server install` on a server and without `server add` on a client,
  vmlab opens no port, starts no other process, and reads no other file, except for one
  look for `labs.json`. The tests of today stay as they are.
- **B7.** Until the release the help of `vmlab` and of `vmlab server` marks server mode as
  unfinished, and each `vmlab server` command prints it too.

## 12. Threat model

### 12.1 What is protected

| | |
|---|---|
| G1 | The accounts of the server: nobody without a paired key can do or learn anything of them |
| G2 | The users from each other: labs, files, consoles, clients |
| G3 | The content of the connection: nobody on the way can read or change it |
| G4 | The files of the client outside of the lab folder and of what the lab file names |
| G5 | The private keys of both sides and the pairing code |
| G6 | The service for paired clients, against somebody on the network who has no key |

### 12.2 Who may attack

| | Attacker | Can do | Is held by |
|---|---|---|---|
| H1 | Somebody on the network without a key | Connect, listen, change, block, flood | C1 to C11, C23, A1 to A5, section 2.7 |
| H2 | A machine that pretends to be the server | Take the address of the server | C3, A2. The server's key is pinned, with no "trust it this time" |
| H3 | Somebody with the pairing command | Pair within 10 minutes when faster than the user | A1, A7, K5. See section 4 |
| H4 | A removed client | Has a key that was valid once | C4, C10, K5, K6 |
| H5 | Another user of the server, or a system account | Use the local socket, connect to the port, look at processes and files | U1 to U6, K2, mode 0700 of the runtime directories, F1 (the mount is closed for others) |
| H6 | A paired client of user A that wants to reach user B | Send any bytes after the handshake | U1, U7, U8. Its bytes only ever reach the link daemon of A, which has only the rights of A |
| H7 | A paired client that is hostile or broken, against its own account | Send broken frames, use up memory, use every command | C16, C17, C20, C21, X2 to X4. It is trusted like the account. The limits keep the damage to that account |
| H8 | A server that is hostile or was broken into, against the client | Answer wrongly, ask for each path, write into the lab folder | F8 to F15, C16. The client gives only what is allowed, whatever the server says. The client's viewer and terminal treat all data of the server as not trusted. PF3 for ports: it can open one from 1024 on at the loopback address, and none that the network reaches unless the lab file says so |
| H9 | A guest | Use its shares, change files there, send bad data | As today (PRD §1.2, §7.5). In addition F10 and F12, because a share now leads to the client |
| H10 | A program that broke the port service | Read and change the traffic of all users, act as each client | B2, P4 and U7 make it hard. It is not held after that: see N1 below |
| H11 | Another account on the client, or a program in it | Look for the socket of the client program, read the key files, look at the process list | P5, K2, mode 0700 of the folders. For the pairing command see H3. Port forwards on the loopback address are open to all accounts of the client, as local ones are today |

### 12.3 What is not protected

These are accepted, and the manual names them.

- **N1.** The port service sees all traffic, and who controls it controls all accounts
  that are allowed for server mode. It cannot do more than those accounts can.
- **N2.** A paired client can do what its account can do through vmlab. That includes code
  in guests, the network of the server as the labs reach it, and the deletion of all labs
  of the account. Pair only machines that you trust.
- **N3.** Root on the server, and on the client, can do everything.
- **N4.** The server gets the lab folder with the right to write. A hostile server can
  change scripts, sources and settings in it that the user may run later on the client.
- **N5.** A paired user can fill the disk, the memory and the processors of the server.
- **N6.** Somebody on the way can see who talks to whom, when and how much, and can cut the
  connection.
- **N7.** A flood from many addresses can keep new connections out. The ones that are up
  stay. The firewall should let in only the networks of the clients.
- **N8.** Somebody who copies the key file of a client is that client until it is removed.
- **N9.** The port is meant for a home network or a VPN. If it may be open to the internet
  is decided in S6.

### 12.4 What the review of S0 checks

For each of H1 to H6, H10 and H11, the place in the code and the test. By hand, in a lab:
an unknown key, a removed key while connected and after it, the key of another account, a
copied pairing command, a wrong server, a flood of open and half-open connections, broken
frames, a second account at the local socket of the server, and one at the socket of the
client program. H7 to H9 are checked again when S1 to S4
have added files, ports, console, clipboard and microphone. The result is in
[s0-review.md](s0-review.md).

## 13. Open points

| | Point | Decided by |
|---|---|---|
| O1 | Decided: no user unit, on WSL and on normal Linux. The first vmlab command starts the client program, also after a restart of the client ([t3-wsl.md](t3-wsl.md)) | T3 |
| O2 | Decided: the way through the port service stays as it is. It fills 1 Gbit/s, and one stream reaches about 3 GB/s without a limit ([s0-connection.md](s0-connection.md)) | S0, part 3 |
| O3 | Decided: messages of bytes, with the content after them. Small files do not come with the list, and `fetch` gets one in one round trip (section 6.5) | S1 |
| O4 | Resolved in section 8.3. Unnamed results go under `vmlab-results/` in the client lab. | S3 |
| O5 | Labs in linked git worktrees on a frozen lab (PRD §21). They need the main checkout, which is outside of the lab folder. Refused until a card covers them | after S5 |
| O6 | Decided for the picture: changed blocks without loss as the base, and VP9 in 4:4:4 for an area that changes all the time. Decided for the clipboard: only when the user asked for it (I12, I13). Decided for the sound: no codec (I16), the microphone off until the user turns it on (I18) | T2, S4 |
