# ADR-0024: One install and one template store for the machine, one daemon for each user

- **Status**: Accepted, partly built (the template store)
- **Date**: 2027-01-01
- **Amends**: PRD §1.2 (one trusted host user) and §4 (the template store in the home)
- **Related**: [ADR-0010](0010-the-supervisor-owns-the-template-store.md),
  [ADR-0017](0017-a-template-version-is-a-base-plus-sealed-variants.md),
  [ADR-0023](0023-a-client-reaches-its-account-through-one-port-service.md)
- **Design**: [`docs/plans/machine-install/`](../plans/machine-install/DESIGN.md)

## Context

vmlab installs into the home of one account. A second user of the machine installs it
again and keeps a second copy of each template, and a template can have many gigabytes. vmlab-hv is a
download that the user unpacks by hand, so vmlab and vmlab-hv can be of two versions. The
daemon starts with the first command, and only server mode has a unit for it.

The operator decided: one install for the machine, one template folder below `/var`, a
group `vmlab` in place of root rights, a systemd unit, and one daemon for each user that
runs as this user. The same installer upgrades existing installs.

The template store was written for one account. It sets no modes, its protection of
templates in use knows the labs of one account, and it checks a template when it is
installed and not when it is used.

## Decision

**Root installs one folder for each version and switches one link. Members of the group
`vmlab` share one template store. Each of them has a daemon, labs and a configuration that
the others cannot see.**

- **One version is one folder** below `/usr/local/lib/vmlab`, with vmlab, vmlab-hv, the
  guest files and the helper. vmlab finds its parts from its own path. An update replaces
  the link `current`, so a break leaves the old version or the new one. A running daemon
  keeps its own folder.
- **The daemon is a user unit**, installed once for the machine, with `vmlab daemon start`
  as its only content. The command line starts the same way.
- **The store sets owner, group and modes itself**, and not by the umask.
- **A template in use has a mark in the store** with the version and the account, and no
  name of a lab. What vmlab cannot read counts as used.
- **A template is checked when it is used.** Files are opened below the folder of the
  version, backing files are checked by the code that opens them, and a script of another
  member runs only after the user has agreed to its exact text.
- **A private store stays beside the shared one.** It has the templates made from the
  user's Apple files, because these carry private files, and those that an upgrade could
  not move.
- **An upgrade moves each version by itself** and leaves a link at its old place, because
  disks name the old path. No disk is rewritten.

## Considered and not taken

- *One daemon for the machine, as root or as an account of its own.* The operator decided
  against it. It would have to keep the labs, secrets and sockets of all users apart by
  checks in our code. Today the kernel does it.
- *A system unit for each user.* It gets new groups at each start, which the user unit does
  not. But only root can restart it, and it would be a second way to start the daemon.
- *Only the daemon of an account of its own may write to the store.* Members could then not
  change each other's templates. It needs a service with its own protocol, for users who
  trust each other with their guests anyway.
- *Programs in `/usr/local/bin` and guest files in `/usr/local/share`.* Two folders cannot
  be replaced in one step.
- *One link for the whole old store.* It is all or nothing, and leaves no private store.
- *New paths in the disks of old labs.* It writes to each disk, snapshot and frozen
  generation, and a break in the middle is worse than a link that stays.
- *A udev rule for the group `vmlab`.* A node has one group, so the rule would take it from
  other programs.

## Consequences

**Gained**

- One copy of each template, and one command that installs everything in one version.
- Labs can start with the machine.
- The checks on templates hold at each start, for one account too where the shared store
  is used.

**Given up**

- Install, update and removal need root.
- Members can change what runs in each other's guests. The group is for people who trust
  each other.
- A new member has to restart the computer, or the systemd of the account, before the
  daemon can use the store.
- Two stores have to be searched, and links stay in the home for as long as old labs do.
- An old version stays on the disk until no daemon runs from it.

**Watch for**

- A new file in a template that is opened without the rules for the shared store.
- A new way to make a disk on a template without a mark.
- A file that vmlab writes into the store with the modes of the umask.
- A path of a version folder that is kept in a file. It is gone after the next update.
- Work that root does in a home.
