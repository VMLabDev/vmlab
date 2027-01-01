# Server mode: the plan

> **Unfinished.** Server mode is not in any release. It stays off, and the help and
> the manual mark it as unfinished, until the last card of step S4 is merged.

You type `vmlab` on your own machine, and the lab runs on a server. Shared folders
and the console feel local.

This is the agreed plan, shortened to what a developer needs. The points under
"Decisions" are decided. A card that cannot keep one stops and says so. It does not
choose another way. Names of commands and times are proposals of the plan, and
[DESIGN.md](DESIGN.md) sets them. [t1-fuse.md](t1-fuse.md) has the measurements that
the file way rests on, and [s0-connection.md](s0-connection.md) those of the encrypted
connection. [s1-files.md](s1-files.md) has both together, as they are now, and
[s1-wsl.md](s1-wsl.md) the same for a client in WSL. [s2-shares.md](s2-shares.md) has the
shared folders of a guest, [s3-ports.md](s3-ports.md) the port forwards,
[s4-console.md](s4-console.md) the console in the native viewer,
[s4-sound.md](s4-sound.md) its sound and the microphone, and
[s4-wsl.md](s4-wsl.md) how that viewer draws in WSL.
[s0-review.md](s0-review.md) is the security review of S0, and
[s1-review.md](s1-review.md) that of the files of the client.

## Decisions

**Scope**

- Client: Linux, and Windows through WSL. Server: Linux.
- Users: one person, or a few trusted people, each with their own account on the server.
- The home network must work well. The internet must be usable later (S6).
- The first release to users comes after S4 and needs S0 to S4.

**Connection**

- vmlab has its own connection to the daemon. No part uses SSH.
- The server has one network port for all users. It is off until an administrator
  turns it on.
- A small vmlab service without root rights owns the port, recognises the key of the
  client and passes the connection to the daemon of the right user.
- Commands, files, console, ports and folders all go through this one connection. It
  is encrypted with TLS 1.3.
- Only the small part between client and server has a version number. On a mismatch
  the message says which side to update.

**Pairing and rights**

- `vmlab server pair` on the server turns pairing on for 10 minutes and prints one
  complete command. The user runs it on the client. It works once. It contains the
  address, a one-time code and the fingerprint of the server's key.
- Each side makes its own key pair and stores only the public half of the other one.
  After that the client connects by itself.
- A user runs the pairing in their own account, and the new key belongs to that
  account. A paired client can do what that account can do through vmlab.
- Users do not see each other's labs.
- Two clients of one user can both see and control a lab. Its files come from the
  client that started it.
- The server lists its paired clients and removes one without effect on the others.
  Users manage their own clients. The administrator can remove any client.

**Start**

- The port service and the daemons of the users start with the machine. An
  administrator installs the service once, may have to allow the start for each
  account, and opens one port in the firewall.

**Commands**

- The user chooses a server once for a lab, or for one command. The choice is in the
  user's own settings on the client, not in `vmlab.wcl`.
- The client sends the command, the server side runs that vmlab command, and the
  output shows on the client. Only vmlab commands run. It is no general shell.
- Without a server setting everything works as today.

**Files**

- Nothing is copied to the server beforehand. The daemon reads what `vmlab.wcl` names
  from the client when it needs it, and writes results straight to the client.
- Paths always mean the client, also `~` and paths outside of the lab folder. The
  client allows only the lab folder and what the lab file names.
- The disks and the state of the machines (`.vmlab`) stay on the server.
- The daemon mounts the folders of the client with FUSE, without root rights. Only
  that user can open the mount. The daemon and helpers such as Samba work with normal
  paths.
- A small vmlab program stays in the background on the client, serves files and
  ports, and starts by itself.
- Templates stay on the server, which pulls and builds them. Members of `vmlab` share `/var/lib/vmlab/templates` alongside their private templates. Account settings and registry credentials stay private.
- Shared folders use the same way. The guest works on the folder of the client, in
  both directions, and there is no synced copy. The client enforces read-only. A
  change on the client can show up about one second later.
- FUSE reports no change that is made on the client. The connection sends these
  changes separately.

**Console**

- First through the existing VNC, then as a compressed picture in the native viewer.

**Disconnect**

- Running machines go on. The client connects again by itself, and console, ports and
  folders come back then.
- Until then an access to a file of the client waits for a short time and then gives
  an error. An `up` that still needs files of the client waits, and then stops with a
  clear message.

## Steps

| Step | What it brings | Done when |
|---|---|---|
| **S0** Connection | Port service, encryption, pairing, several users on one port, removal of a client, the service on the server, `status` as the first command | An unpaired client gets nothing, a removed client is cut off, two users on one port cannot reach each other, and a security review of this part has passed |
| **S1** First useful version | Server setting, lab files read from the client, `up`, `down`, `destroy`, `status`, `exec`, `shell`, `logs`, snapshots, basic console. A lab with a shared folder gets a clear refusal | A lab runs from a Linux and from a WSL client, and its machines survive a cut connection |
| **S2** Shared folders | Read and write in both directions, for Linux and Windows guests | The speed is measured against a local share, and a cut connection loses no finished write |
| **S3** Files and ports | Port forwards open on the client. `cp`, screenshots and recordings land on the client | A forwarded port opens in a Windows browser through WSL |
| **S4** Good console | Compressed picture in the native viewer, resize, clipboard, sound and microphone | The delay is measured, and normal desktop work is comfortable on the home network |
| **S5** Daily development | Dev machines, shared apps from Linux and Windows guests | A source folder on the client syncs with the guest both ways, and a conflict stops with a clear message |
| **S6** Internet | Settings and tuning for a slow, distant connection | S1 to S5 are usable with an added delay and limited speed in a test |

S0 comes first, then S1. S2, S3 and S4 can run side by side after that. Shared apps
from Windows guests need S4.

Three short tests come before the steps that depend on them:

- **T1**, before everything else: a FUSE mount of a client folder. Done. It works with
  limits ([t1-fuse.md](t1-fuse.md)).
- **T2**, before S4: the native viewer in WSL, and the video compression of a server.
  Done. The viewer runs in WSL, but it must be able to draw without Vulkan. Changed
  blocks without loss are enough for desktop work at home, and only video needs a codec
  ([t2-console.md](t2-console.md)).
- **T3**, before S1: does WSL keep the background program running when no window is
  open? Done. Only when a Windows program holds it, and vmlab can start it that way
  ([t3-wsl.md](t3-wsl.md)).

## Risks

- **R1.** Many small files are slow over the connection, also at home. An ISO file on
  the client makes an installation slower, and the client must stay connected until
  its end.
- **R2.** Until S4 the console sends uncompressed pixels. That is fine for setup work
  and poor for video.
- **R3.** Folders on the Windows drive (`/mnt/c`) are slow and do not report changes.
  Labs belong into the file system of WSL.
- **R4.** vmlab owns the security of a network port that can control machines and
  files. The service behind it sees the traffic of all users. So S0 is a step of its
  own with a review. Over the internet a VPN in front of the port is the safer
  choice, and S6 decides if an open port is acceptable.
- **R5.** Everybody with an account can run machines and fill the disk or the memory
  of the server. There are no limits per person.

## Left out

- USB devices of the client. Devices that are plugged into the server work.
- A folder of the server or of a guest that opens on the client. `vmlab cp` does this.
- A synced copy of shared folders.
- Roles, and a lab that a team shares.
- A native client for Windows or macOS.
- One lab over several servers.
