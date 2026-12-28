# ADR-0023: A client reaches its account through one port service

- **Status**: Accepted, not built. Server mode is unfinished until its first release
- **Date**: 2026-12-28
- **Amends**: PRD §1.2 (one trusted host user), §3 and §3.1 (all control sockets are
  local)
- **Related**: [ADR-0003](0003-decisions-are-values-computed-before-execution.md),
  [ADR-0007](0007-the-wire-protocol-carries-a-typed-vocabulary.md),
  [ADR-0010](0010-the-supervisor-owns-the-template-store.md),
  [ADR-0011](0011-a-lab-name-is-its-host-global-runtime-identity.md),
  [ADR-0012](0012-vmlab-terminates-ssh-on-the-host.md)
- **Design**: [`docs/plans/server-mode/`](../plans/server-mode/DESIGN.md)

## Context

Server mode lets a user type `vmlab` on one machine while the lab runs on another. The
agreed plan sets the frame: vmlab's own encrypted connection without SSH, one network
port for a few trusted users who each have an account on the server, a service without
root rights that recognises the key of the client, and no copy of the lab folder.

Today every control socket is a unix socket in a directory that only its user can open.
The wire protocol has no version, so the CLI refuses a daemon of another build. Paths in
requests are paths of the one host. None of this carries over a network as it is.

A test showed that a FUSE mount of a folder on the client carries labs, shares and Samba,
under rules. One of them is that a program that works on the mount must not be the one
that brings the connection back.

## Decision

**One port service ends TLS for all users, and hands each connection to a daemon that
runs in the account of the client's key. The kernel says which account a daemon belongs
to. The server side runs its own `vmlab` with the client's list of arguments.**

- **Keys instead of certificates.** TLS 1.3 with `rustls`, Ed25519 raw public keys on
  both sides, each compared with the stored key of the other side. No authority, no
  resumption, no early data.
- **The account comes to the service.** The service has no rights to reach into an
  account. A daemon of the account connects to the service's local socket, and
  `SO_PEERCRED` gives its uid. A connection is passed as one end of a socket pair. The
  service copies bytes after that and reads no frame.
- **A link daemon for each account**, apart from the supervisor. It holds the connection
  and the FUSE mount. The supervisor and the lab daemons do not know the network.
- **Commands and not requests cross the network.** The link daemon starts the server's
  own `vmlab` with a list of arguments that one table allows. The daemon protocol of
  ADR-0007 stays local and keeps its rule of one build. Only the small protocol between
  client and link daemon has a version.
- **Only the client opens channels**, and it decides alone which files it serves.

## Considered and not taken

- *SSH, or the cross-host trunk of PRD §9.2.* The plan excludes both. The trunk carries
  network frames between supervisors and knows no accounts.
- *Each account ends its own TLS*, with a service that only passes sockets on. The
  service would see nothing. But it could not recognise the key of the client, strangers
  would reach a process with the rights of a user, and limits and removal would have no
  single place.
- *One port for each account.* The plan asks for one port, and one firewall rule.
- *The daemon protocol over the network.* It would need a version for each request and
  each reply, and a client that knows all of them, for every release from then on.
- *QUIC.* Separate streams without waiting for lost packets are of use on the internet.
  At home they are not, and QUIC would need another way to hand a connection to an
  account. S6 may open this again.

## Consequences

**Gained**

- Client and server can be of different builds, with one small protocol to keep stable.
- A user on the network port can reach only the account of the key, by the rights of the
  kernel and not by a check in our code.
- Pairing, limits and removal have one place.
- Without `vmlab server install` and `vmlab server add` nothing changes.

**Given up**

- The port service sees the traffic of all users and could act as each of them. This is
  accepted for a few people who trust each other, and is the reason for the security
  review before anything is built on it.
- Each byte is copied one more time on the server.
- The server needs systemd, and an administrator for the installation.
- vmlab owns the security of a network port from now on.

**Watch for**

- Protocol code that moves into the port service. It may read the first bytes and the
  pairing message, and nothing after them.
- A host path that is opened without the resolver of the lab. On a server it would reach
  the disk of the server in place of the client's.
- A message with which the server could widen the list of files that the client serves.
- A new command that lands in the table without a decision.
