# Machine install: the design

> **Partly built.** This is the design for installing vmlab once for the whole machine.
> Sections 2 to 6, 9 and 10 are in the code. No release has the new layout yet, so
> `install.sh` installs each released version per user, as before.
> [The manual](../../manual/) describes both layouts and how the signed list selects one.

vmlab is installed for the machine and not for one account. Each user still has an own
daemon, own labs and an own configuration. Templates are shared by the members of the
group `vmlab`. The decision is recorded in
[ADR-0024](../../adr/0024-one-install-and-one-template-store-for-the-machine.md).

Each rule has a code, and each rule names its test. The number in brackets is the part of
the work that builds the rule and the test: 2 store, 3 protection, 4 unit, 5 helper and
devices, 6 installer, 7 upgrade, 8 manual, 9 proof in virtual machines. "Two accounts" is
the e2e scenario `store_accounts`, with two members and one account outside the group. When the code shows
that a rule is wrong, the part that finds it changes the rule here and says why.

## 1. What goes where

| Path | Owner, mode | Content |
|---|---|---|
| `/usr/local/lib/vmlab/<build>/` | `root:root` 0755 | One complete version: `bin/`, `hv/`, `guest/`, `config-weave/`, `share/`, and `system/` with the unit |
| `/usr/local/lib/vmlab/<build>/bin/vmlab-fastpath` | `root:vmlab` 0750, two capabilities | The helper of the fast path |
| `/usr/local/lib/vmlab/current` | `root:root` | Link to the version in use |
| `/usr/local/bin/vmlab`, `vmlab-hv`, `vmlab-hv-viewer`, `config-weave` | `root:root` | Links through `current` |
| `/usr/local/lib/systemd/user/vmlab-daemon.service` | `root:root` 0644 | The unit, for each member |
| `/usr/local/share/applications`, `icons` | `root:root` | Links to the viewer's desktop file and icons |
| `/var/lib/vmlab/` | `root:root` 0755 | The parent of the shared store |
| `/var/lib/vmlab/templates/` | `root:vmlab` 2770 | The shared store |
| `~/.local/share/vmlab/templates/` | the account | The private store (S3), and links to moved templates (V3) |

Labs, state, sockets, the OCI image cache, the configuration and `host { apple }` stay
where they are, private to the account.

## 2. Programs (Q10, Q11)

- **L1.** One version is one folder, `<version>-<first 8 digits of the SHA-256 of its
  SHA256SUMS>`. It holds vmlab, vmlab-hv with its libraries, the guest files with the
  firmware, the helper, the port service and config-weave. This changes P1, which put
  programs in `/usr/local/bin` and guest files in `/usr/local/share/vmlab`. Separate
  folders cannot be replaced in one step, and one folder behind one link can.
  *Test (6):* kill the installer at each step. `vmlab`, `vmlab-hv` and the guest files
  that run afterwards name one build.
- **L2.** An install fills a new folder beside the others, checks it, sets the modes and
  the capabilities, and then renames a new link over `current`. Nothing in a folder
  changes after that. When a folder of the same build is damaged, or `--no-fastpath`
  changes the rights of its helper, the repaired one is a new folder, `<build>-2`, and
  the link turns to it. *Test (6):* as L1, and a second install of the same build changes
  no file.
- **L3.** vmlab finds its own parts from its own real path: `../guest`, `../hv/bin`,
  `../config-weave` and `vmlab-fastpath` beside it. `VMLAB_GUEST_ASSET_DIR` comes before
  that, and the places of today come after it. What somebody wrote for config-weave and
  for the viewer also comes before it, as in L4: `config_weave_bin_dir` and
  `VMLAB_CONFIG_WEAVE_DIR`, and `vmlab_hv_viewer` or the viewer beside `vmlab_hv`.
  `config-weave/` has the binaries directly in it. A build from source has no such folders
  and sees no change. Built in `src/own_parts.rs`. *Test (6):* unit test of the order. In
  the VM, an old bundle on `PATH` and in `~/.local/share/vmlab/guest` is not used.
- **L4.** `vmlab_hv` in the host configuration still wins, because somebody wrote it. When
  its version is not the one of vmlab, `vmlab doctor` and each start warn and name the
  setting. `vmlab-hv --version` gives the version, which a release sets to the one of
  vmlab. A vmlab-hv from before that option ends with exit code 2 and counts as older. Two
  builds from source have the same version, so there is no warning between them. Built.
  *Test (6):* unit test of the warning.
- **L5.** A running daemon goes on with its own folder: `/proc/self/exe` is the real path,
  so it starts lab daemons, vmlab-hv and the helper of its own version after an update
  too. The installer deletes an old folder only when no process runs from it. Otherwise
  the next run of the installer deletes it. *Test (6):* update while labs of two users
  run. Both labs go on, and a VM of the old daemon can restart.
- **L6.** A file that vmlab writes for later, such as a unit, names `/usr/local/bin/vmlab`
  and never the folder of a version. *Test (4):* unit test of the unit text for a program
  below `/usr/local/lib/vmlab`.

## 3. Where vmlab looks for templates (Q1, Q9)

- **S1.** The order is:
  1. `template_store` in the host configuration.
  2. `/var/lib/vmlab/templates`, when it exists, and `XDG_DATA_HOME` is unset, empty or
     `~/.local/share`.
  3. `templates` in the data folder of the account, as today.

  It is a setting in the file and no environment variable, because the command line, the
  supervisor and the lab daemons must all use the same store, and a unit does not have
  the variables of a shell. It is an absolute path. A folder that the account owns and that
  has no setgid bit is the account's own store in another place: it replaces the private
  store and has none of the rules below. Each other folder is a shared store, with its own
  group in place of `vmlab`. *Test (2):* unit test of all cases.
- **S2.** No test reaches the shared store. Tests that start the program set
  `XDG_DATA_HOME`, which rules out step 2. Test builds of the crate have no step 2.
  *Test (2):* a run of the program with `XDG_DATA_HOME` set, in a container that has a
  shared store, lists none of its templates.
- **S3.** When the shared store is in use, the private store of the account stays in use
  beside it. It has the templates that must not be shared (T6) and the ones that the
  upgrade could not move (V5). Listing and lookup see both. The highest version wins, and
  the private one when both have the same version. A link in the private store that leads
  into the shared one is not listed again. `template list` marks private templates. A
  change goes to the store that holds the version, so an overwrite, a variant or a removal
  never leaves the version that was in use in front of the changed one. When the private
  folder as a whole leads into the shared one, there is no private store.
  *Test (2):* unit tests, one for each sentence.
- **S4.** An existing shared store that the account may not open is an error, not a reason
  to use another store. The text says which of these it is: the account is not in the
  group (with the command that adds it), the account is in the group but this session or
  this daemon is older than that (with the steps of A6), or the modes of the store are
  wrong. *Test (2):* two accounts, with a member, a member with an old daemon, and an
  account outside the group.
- **S5.** `vmlab doctor` names the store and the step of S1 that chose it.
  *Test (2):* unit test.
- **S6.** `/var/lib/vmlab/templates` may be a mount, or a link that root owns, so that an
  administrator can put it on a large disk. *Test (2):* unit test with a link.
- **S7.** The OCI image cache stays private to the account. Its content is public data
  that can be fetched again, and sharing it would need the rules of sections 4 to 6 a
  second time. *Test (2):* unit test of its place.

## 4. Owner, group and modes (Q2)

- **M1.** In the shared store each folder is 2770 and each file 0440, with the group
  `vmlab`. The owner is the account that installed it. `.lock` is 0660 and the installer
  creates it. vmlab sets modes and group itself and does not rely on the umask, because a
  umask of 077 gives folders that no other member can read or delete. *Test (2):* two
  accounts, each with umask 077 and 022: pull, build, import, variant, metadata.
- **M2.** Folders in progress (`.staging-*`, `.oci-pull/op-*`, `.next-*`, `.old-*`) are
  2770 from their creation, and so are the folders in them. Files in them may be private
  until M3. Linux has no call that makes a folder with this mode under each umask, so a
  break between the two calls leaves an empty closed folder. The sweep removes an empty
  folder without opening it, and a folder that stays in the store (`<arch>`, `<name>`,
  `variants`) gets its mode under another name and is then renamed. So another
  member can remove what a break left behind. The lock on the folder that exists today
  tells a live one from a dead one. *Test (2):* one account is killed in the middle of a
  pull, and the daemon of the other one removes the rest, with closed folders in it.
- **M3.** Modes and group are set before the rename that makes a version visible. A rename
  from a home folder keeps the group that the files had. The same holds for metadata that
  is rewritten. *Test (2):* install from a folder in the home, on the same file system.
- **M4.** Nobody writes into a finished version. Metadata is replaced by a rename, a
  variant is added as a new folder. *Test (2):* unit test: the modes after each change are
  those of M1.
- **M5.** An account outside the group sees that the folder exists, its owner and its mode,
  and nothing in it. *Test (2):* two accounts.
- **M6.** In a private store nothing of this applies. Modes are as today. *Test (2):* the
  tests for one account stay as they are.
- **M7.** Each member can rename a folder in progress and put a link to the home of another
  one in its place. So vmlab sets modes, copies into a staging folder and removes leftovers
  through folders that it has open, from the folder of the store down, and follows no link
  there. A file with a second name is refused, because its mode would change for both. A
  file that is written in such a folder is never written through a link. The same holds for
  `.oci-pull`, `<arch>` and `<name>`: where one is a link, a pull, an install, a removal and
  the recovery of an interrupted swap do nothing behind it. Only the store folder itself may
  be one (S6). Each write, rename and removal goes to a name in a folder that is open
  (`Held` in `src/staging.rs`), so the result is in the folder that was checked whatever has
  its name by then. *Test (2):* unit tests with a link in place of each of these folders, in
  a staging folder and on the way to it, and with a swap after the folder was opened, for
  `<arch>`, `<name>` and the version and for a write, a rename and a removal. Two
  accounts: a link at `.oci-pull`.

## 5. Protection of templates in use (Q3)

The lab registry names a lab only while it has a daemon. It cannot answer for stopped
labs, and it says nothing about other accounts.

- **U1.** A mark is the empty file `.uses/<arch>/<name>/<version>/<uid>` in the shared
  store. It says that the account with this uid needs this version. It names no lab, no
  machine and no path. *Test (3):* two accounts: the store has no name of a lab in it.
- **U2.** Each account has a private list in its state folder: for each version, the disks
  that need it. Before a clone, a build or a freeze uses a version, vmlab adds to the list
  and then sets the mark, under the shared lock that a clone takes today, and then makes
  the disk. Each start of a machine does the same for the chain of its disks, which covers
  a lab that came back from a backup. `vmlab lab move` copies the entries to the new place
  before it moves the disks. The list is `template-uses.json`, and it also has the disks on
  templates of the private store and of a store of one account, where no mark is needed.
  Built in `src/template/store/uses.rs`. *Test (3):* kill between mark and clone, and a
  restored lab folder.
- **U3.** A daemon corrects the marks of its account at its start and after a destroy. It
  drops an entry only when the folder of the lab can be read and the disk is not in it, or
  no longer needs the version. A lab folder that is missing or cannot be read counts as
  used, because it can be on a disk that is not mounted. So does one without its lab file,
  and working data that is empty: the folder of a file system that is not mounted looks like
  that. Where the working data is not in the lab folder (`VMLAB_WORK_DIR`), only a destroy
  or U4 drops the entries of a folder that is missing. The daemon is the supervisor at its
  start. A build drops its own entry at its end. It
  counts for the base alone, so that it can replace the variant that it builds again. *Test (3):* unit test for each
  case, and a lab folder that was deleted by hand.
- **U4.** `vmlab template uses` lists the versions that the account holds, with the lab and
  the reason. `vmlab template uses --forget <lab folder>` drops the entries of a folder
  that is gone, and refuses while a disk is still there. So no mark stays for ever without
  a way to clear it. A client of a server runs `--forget` on the server, which knows the
  folder by another path. *Test (3):* the deleted lab of U3.
- **U5.** Remove, prune, `template clean`, an install that replaces a version, and a variant
  that is built again look for marks under the exclusive lock. A mark of another account
  stops them. The text names the account and nothing else. When the marks cannot be read,
  the version counts as used, also against `--force`. A mark counts for the version with all
  its variants, because it does not say which disk is needed. *Test (3):* two accounts, each of the five ways, with the
  lab and the daemon of the other one stopped.
- **U6.** The labs of the own account are checked with the scan of today and with the
  private list, which adds the stopped ones. That holds in a store of one account too. *Test (3):* the tests for one account are green without a change.
- **U7.** `--force` passes over the labs of the own account, as today, and over marks of a
  uid that has no account any more. For an account that exists it is not enough: the
  command needs `--used-by <account>` too, which the refusal prints. It is a guard against
  a mistake and no right: a member can delete files in the store anyway. Prune and clean
  never pass over a mark. *Test (3):* two accounts, and a deleted one.
- **U8.** The marks of a deleted account still count. The text says "an account that no
  longer exists (uid N)". If a new account gets this uid, its daemon corrects the marks at
  its first start. *Test (3):* as U7.
- **U9.** Removing a version removes its marks with it. *Test (3):* unit test.

## 6. What members can do to each other (Q4)

Members trust each other with the content of guests. A template from a member can contain
anything, and a member can change or delete any template in the store. What a template must
never do is reach the host account of the one who uses it.

A store of one account holds only what this account put there, so checks at the install are
enough for it. A shared store needs them when a template is used too:

| Part of a template | At install and import | When it is used |
|---|---|---|
| Links instead of files | Disk and variants | No. Added by T1 |
| Backing file of the base and of variants, external data file | Yes | No. Added by T2 |
| Names in the metadata | Yes | Only the names that the user wrote. Added by T3 |
| First-boot script | Trusted repository, or `--trust-scripts` | No. Added by T4 |
| Firmware variables, boot logo, m1n1, boot files and the SEP's files of macOS | They exist | They exist. Added by T1 |

- **T1.** In the shared store each file of a version is opened from the folder of the
  store down, and a link anywhere on the way is refused (`openat2` with
  `RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS`). It must be a regular file. The first design
  said from the folder of the version down. That folder is itself found through `<arch>`
  and `<name>`, which each member can replace, so the way starts where only root writes.
  The code is `vmlab_disk::shared`. A process names the stores once, and each open there
  asks it, so that no caller can forget the rule. A path that leads into the store
  through a link outside of it (V3) gets the rules too. vmlab-hv gets the stores in the
  machine description. The marks of section 5 and the chains that the private list follows
  have the rules too. *Test (2):* a link in place of each file in the table and of each
  folder above it, and two accounts.
- **T2.** The base has no backing file, a variant has exactly `../../disk.qcow2`, and none
  has an external data file. The check belongs to the code that opens the chain
  (`vmlab-disk`, so also vmlab-hv), on the file that it has open, at each start and not
  only at the clone. A check before the start could be passed by a change after it.
  The fallback `qemu-img` opens files itself, so there the check comes before it, and the
  manual says that this is weaker. *Test (2):* a variant that names a private file, put
  there before the clone, and after the clone before a second start, with both image
  tools.
- **T3.** Architecture, name and version in the metadata are those of the folder. A list
  leaves a version out that says something else. *Test (2):* unit test.
- **T4.** A script of a template runs on the host with the rights of the user, and can read
  each file of the user. So a script from the shared store runs only when the account has
  agreed to exactly this text. An install by the account itself counts as this, after the
  checks of today. A variant that it adds counts for the script of this variant alone,
  because the base and the other variants can be from another member. An import takes the
  metadata from the archive itself and writes none into its staging folder, where another
  member could replace it before the agreement. For a template that
  another member installed, `up` stops before it makes the clone and prints the command
  `vmlab template trust <template>`, which shows the script and keeps its SHA-256 in
  `trusted-scripts/` of the state of the account. vmlab reads the script once, and runs
  the text that it checked. A build on such a template asks too, because it runs the
  script of its source. Without a terminal the command needs `--yes`, so that a program
  can agree only when somebody wrote this down. *Test (2):* two accounts: refused, agreed,
  and refused again after a change. *Test (2):* an import while another member puts other
  metadata into its staging folder.
- **T5.** Other settings in the metadata (profile, CPUs, memory, firmware, display, logins)
  only describe the guest. A `login` in a template has its password in plain text, and
  each member can read it. So the manual says: no password in a shared template that is
  used elsewhere. *Test (2):* the metadata schema has no new field with a path of the host
  (a unit test lists the fields, so a new one needs a decision).
- **T6.** A template made from the user's Apple files is never in the shared store. Beside
  the disk it has the key bags and, with `sep_session`, the fields that the user gave for a
  session. vmlab keeps both files at mode 0600 today. The disk has the account of the
  build. So each version with the mark `apple-derived` is installed in the private store.
  Where the private folder leads into the shared store, the install of such a version is
  refused. *Test (2):* unit test of the install, and the upgrade leaves such a version in place (7).

## 7. The daemon (Q5, Q7)

- **A1.** The unit is a user unit, installed once for the machine and turned on for all with
  `systemctl --global enable`. It is the unit that `vmlab server` writes today, with the
  same name. Its text is the file `build/vmlab-daemon.service`. The release has this file, and
  vmlab makes the unit for a home from it. A system unit with the user as its instance would need root to restart it, and
  would be a second way to start the daemon, outside the user's session manager that
  the command line uses. *Test (4):* VM: two users have one daemon each.
- **A2.** The unit has `ConditionGroup=vmlab`, so it does nothing for accounts outside the
  group. *Test (4):* an account outside the group that starts with the machine has no
  daemon.
- **A3.** It starts at boot for accounts with lingering. The installer turns lingering on
  for the account that it adds (I3). Other members start theirs at the first login.
  *Test (4):* restart of the VM, no login, the daemon answers.
- **A4.** There is one way to start: the unit runs `vmlab daemon start`, and that is the same
  function that each command uses. Two at the same time both start a supervisor, and the
  lock beside its socket lets one of them live. The one that loses ends with the exit code of
  a conflict. Then its starter waits for the other one, and does not start a supervisor outside
  of a scope, which would end with the unit. *Test (4):* 20 first commands and the unit at
  the same time give one supervisor, and all succeed.
- **A5.** The supervisor runs in a scope of its own. A stop, a restart or an update of the
  unit stops no lab. A restart of `user@<uid>.service` does. *Test (4):* stop of the unit
  with a running lab.
- **A6.** A new group applies to new sessions only. With lingering the user's systemd goes on
  after a logout, so a new login is not enough for the unit. The installer and the error of
  S4 print:

  ```
  Your account is in the group vmlab now. To use it, restart the computer.
  Without a restart:
    1. Run: vmlab daemon stop. It also stops your labs.
    2. Save your work and log out. The next step ends every program of your account.
    3. As another user or as root: sudo systemctl restart user@<uid>.service
    4. Log in again.
  ```

  Without systemd it prints step 1 and then: log out and log in again. Step 1 is needed
  there too, because the daemon goes on after a logout. The scope of a supervisor has the groups
  of what started it. So after steps 1 and 2 alone, the first command of a new login over SSH or
  on a console starts a daemon with the group. A terminal of a desktop can be a child of the
  user's systemd, and its commands do not have the group, so the text keeps step 3. *Test (4):* the steps in a VM, with
  the groups of the daemon read from `/proc`.
- **A7.** A unit in the home hides the one of the machine. `vmlab server pair` and the upgrade
  turn off and delete a `vmlab-daemon.service` in the home that has the mark of vmlab.
  `Environment=` lines that differ from the default go into a drop-in
  (`vmlab-daemon.service.d/account.conf`), which systemd adds to the unit of the machine.
  Without an old unit, the first `pair` writes the folders of vmlab that its shell has set
  differently there, and not its `PATH`. All this is only for members of the group. An account
  outside of it keeps the unit in its home, because the one of the machine does nothing for it.
  A unit without the mark is named and left. `vmlab-link.service` stays in the home,
  because only accounts with clients need it. It is rewritten when it names another
  program, and restarted only when no lab of a client runs, as today. *Test (4):* an
  account with both old units, and one with a unit of its own.
- **A8.** Without systemd, also in WSL, the first command starts the daemon as today. *Test
  (4):* a container without systemd.
- **A9.** The start and the stop of the supervisor each stay one function, so that WSL can
  later hold its distribution there while a machine runs. Nothing of that is built here.
  *Test (4):* A4 covers it.
- **A10.** `vmlab daemon status` and `vmlab doctor` say how the daemon was started and whether
  it starts with the machine. *Test (4):* VM, both ways.

- **A11.** A shell of `su` or `sudo` has no `XDG_RUNTIME_DIR`, and vmlab used a folder below `/tmp`
  then. Beside the unit that would be a second daemon of the same user with the same
  list of labs. So without the variable vmlab uses `/run/user/<uid>` when it is there. It goes on
  with the folder below `/tmp` while a daemon runs there, also when that is only the daemon of
  a lab. The command that starts a supervisor tells it which folder it picked. A variable that is set is used as it
  is. *Test (4):* half of the commands of A4 have no such variable.

The unit gets the `PATH` of the user's systemd, which has `/usr/local/bin` and not
`~/.local/bin`. Tools in other places need a line in `~/.config/environment.d/`. The manual
says so.

## 8. The helper and the devices (Q6)

- **G1.** The helper is `root:vmlab` 0750. No new check is needed: the kernel stops an account
  outside the group, and the helper serves every caller when root owns its file. The copy of
  an old install still serves only its owner. *Test (5):* two accounts, both files.
- **G2.** Each tap belongs to the account that asked for it (`TUNSETOWNER` with the real uid,
  right after the first queue, before the tap is up). The kernel has no call that makes a tap
  with its owner in one step, and another member can take a queue between the two. So the
  helper then asks the kernel about the tap, and gives it up when it has a queue that the
  helper did not open, another owner, a group, or the flag that keeps it without a queue. The
  owner set once is not enough: whoever holds a queue can set these too, without any right,
  and then close the queue. All the facts come from one answer of the kernel. When they are
  right, no stranger holds a queue, so none can change the owner, and the owner keeps
  strangers from taking one later. Whoever held a queue can also have left a setting that no
  such answer shows: a packet filter, an address filter, an eBPF program that filters or
  picks the queue, the send buffer, the size and byte order of the header, the offloads, the
  link type, the carrier. So after this check, and before the tap is up, the helper sets each
  of them as it was, and gives the tap up when one cannot be set. Only the MAC address of the
  device stays as it is, because nothing reads it. The helper passes no name, map or program
  of one connection to another. *Test (5):* a second account cannot open a tap of the first
  one by its name. While it takes queues all the time, and also makes itself the owner or
  sets the flag and leaves, each tap that the helper hands out belongs to the first account,
  has no strange queue, loses no frame though the second account leaves filters, and is gone
  after its release. Each filter, the header and the carrier lose frames before the reset and
  none after.
- **G3.** The rights of the devices come from the groups of the distribution:

  | | `/dev/kvm`, `/dev/vhost-net` | Render nodes | `/dev/net/tun` | `/dev/udmabuf` | Groups to add |
  |---|---|---|---|---|---|
  | Debian 13, Ubuntu 24.04 and 26.04 | `kvm` 0660 | `render` 0660 | 0666 | `kvm` | `vmlab`, `kvm`, `render` |
  | Fedora 44, Arch | 0666 | 0666 | 0666 | `kvm` | `vmlab`, `kvm` |

  On Debian and Ubuntu a person at the screen gets these devices without a group, and a
  daemon without a seat does not. So the installer adds the account to `kvm`, and to
  `render` when the rule of the distribution is not 0666. Both groups are needed only by
  members of `vmlab`, and no rule for devices changes. A udev rule was not taken. It can
  give the node to only one group, which takes it from other programs, or it needs
  `setfacl`, which is not on every system, and does not cover `/dev/vhost-net` before its
  module is loaded. *Test (5):* a VM of each family: a daemon without a login starts a VM
  with KVM and with a GPU where there is one.
- **G4.** `vmlab doctor` opens each device in the daemon and not in the shell, because the two
  can have different groups. It names the missing right and the command. When the account is in
  the group already, it says that the daemon is older than that, with the steps of A6. It
  starts no daemon: without one it opens the devices itself and says so. Only `/dev/kvm` is a
  failed check. The others are a note, because only some machines need them. *Test (5):* an
  account without `kvm`, before and after it joins, with the old daemon and with a new one.

Devices for USB and GPU passthrough keep the rules that they have today.

What a member reaches through the helper, from a review of its code:

| | What a member can do | What stops the rest |
|---|---|---|
| Programs | Load the two BPF programs that are built into the helper | No request has a program, an object file or the name of an interface. An unknown request or field is refused before any kernel call |
| Maps | Write the maps of an own connection: slots that lead to own taps, and unicast MACs | Each start of the helper is a process with one connection. It pins no map, gives out no descriptor of one, and opens none by its number |
| Taps | Make taps, and do to them what the holder of a queue can, such as keep one after the helper ends. Hold a queue of a new tap of another member until the helper has asked the kernel about it | G2: the helper gives up a tap with a strange queue, another owner, a group or the permanent flag, and takes back every setting that a closed queue can have left, before the tap is up. A slot or a release takes only a tap that this connection made |
| Sockets | Put own unix sockets into an own map | The caller must hold the socket, and its kind is checked |
| Network of the host | Nothing | The tap gets its program and the blackhole qdisc before it is up, and keeps both until it is gone. The program drops what it does not know. When the caller ends the helper too early, the tap stays down, and only `CAP_NET_ADMIN` can change that |
| The helper of another member | Nothing | It runs with the uid of that member, so the kernel refuses signals and tracing. |
| Names and numbers | Read the name, the owner and the counters of each tap in `/sys/class/net`, as every account can | Accepted: there is no name of a lab or a machine in them |
| Amount | Make many connections, taps and maps | Accepted (W1). The memory counts for the account. A member who takes queues of new taps all the time makes the helper of another one give them up, and the lab then uses the slower path |

## 9. The installer (Q7, Q11, Q12)

- **I1.** A signed `SHA256SUMS` that lists `vmlab-system-<version>.tar.gz` (the one file
  `vmlab-daemon.service`, from `build/`) means the layout of this document. Without it the
  script does exactly what it does today, per user, for all older versions. The signed list decides and not a comparison of versions,
  so a local build works too. `install.sh` is public after each merge, before a release
  with the new layout exists, so this rule comes with the first change of the script. On a
  machine with the new layout, and when started with `sudo` from an account, an older version
  is refused, and the text has the right command. *Test (6):* compare the files installed with `--version 0.53.0-alpha`
  by the old and new scripts. This release is signed. A build of our own is tested
  with a throwaway key and `--release-key`.
- **I2.** The script can be started with `sudo`, or without it, when it asks for it once. The
  work of root is one text inside the script, as the text for the helper is today. Root
  downloads into a folder that only root can write, and checks and installs from there. It
  takes no file, no path of a program and no variable from the account. `cosign` runs as
  root only when root owns it and its folder. Otherwise it runs as the account, on files
  that the account can only read. Root resolves a path that somebody can have put a link in
  one time, checks the real path and uses only that one. The variables of the script count only when root gets
  them (`sudo NAME=... sh install.sh`), and the file of `--release-key` must be one that
  only root can change. *Test (6):* an account that replaces each file it can
  reach during the install changes nothing that is installed.
- **I3.** It creates the group as a system group, and adds the account that called `sudo`, or
  the one of `--user <name>`: the groups of G3 and lingering. Started by root without
  either, it adds nobody and prints the command. `--user` also works alone, for the next
  member. *Test (6):* VM: each of the ways.
- **I4.** The capabilities of the helper are set without a question, also in each update.
  `--no-fastpath` leaves them off. WSL 2, a `nosuid` mount, a missing `setcap` or an error of
  `setcap` gives a warning, and the install goes on. *Test (6):* an install on a `nosuid`
  mount ends with exit code 0 and the warning.
- **I5.** An update stops no daemon and no lab. It names the accounts whose daemons still run
  the old version, and what each has to do: `vmlab daemon stop`, which stops the labs, and the
  next command starts the new one. The new `vmlab` refuses to manage the labs of an older
  daemon, also with `vmlab down`, so the text names the program of the old folder for that. *Test (6):* as L5.
- **I6.** `--uninstall` stops when daemons run, and names their accounts. With a yes for each
  account it stops them, which stops their labs. Then it removes the links, all version
  folders and the unit. It asks for each of these by itself: the shared templates, with the
  accounts that have marks. The group, only when the templates are gone, because its number
  could go to another group. Root deletes nothing in the store: each owner of something in
  it does, with the rights of that account (M7). While the port service of server mode is
  installed it stops, because only `vmlab server uninstall` removes that. In a VM made by
  vmlab the guest agent, a file beside the version folders, stays. It never touches labs, private stores or configurations, and says
  where they are. It names lingering and the groups `kvm` and `render`, which stay. *Test
  (6):* VM: removal with no to all, and with yes to all.
- **I7.** Each question has the answer no by default, and without a terminal the answer is no.
  The script never waits then, and ends with a list of what is left to do. *Test (6, 7):* each
  run also without a terminal.
- **I8.** `--bin-dir`, `--guest-dir` and `--no-guest` are refused for the new layout, and the
  text says why. *Test (6):* each option.

## 10. The upgrade (Q8)

The upgrade works from **v0.51.0-alpha**. An older install is left as it is. The text says
to install v0.53.0-alpha with the same script first (`--version 0.53.0-alpha`, per user as
before), to start each lab once, and to run the upgrade after that.

v0.53.0-alpha is signed, so this step verifies it with the existing release key, as each
install does. Versions v0.50 through v0.52 remain unsigned. The installer asks the new vmlab
(`vmlab account upgrade --check`) before it changes anything, also before it adds a member.
The step in between is allowed on a machine that has the new layout already. *Test (7):*
start with an install older than v0.51.0-alpha and follow the printed steps to the end.

The installer never works in a home as root. Its last step is `vmlab account upgrade` as the
account, which gets its new groups at once that way. It hands over the terminal only when this
account sits at it: with `--user` for another account nobody is asked. The variables come from
a login shell of the account, because those of the installer are of root. Each other user of the machine runs the
same command without root. The command does these steps, and can be run again at any time:

- **V1. Find.** It looks for vmlab in `~/.local/bin`, in the `PATH` of a login shell, and at the
  program of the running supervisor. It looks for guest files in the data folder and in
  `VMLAB_GUEST_ASSET_DIR`. `--old-bin-dir` and `--old-guest-dir` name other places. A file
  counts as an old install only when it says so itself (`--version`, the layout of the guest
  files). An account that cannot open the shared store is asked nothing and keeps all,
  because the new vmlab does not work for it yet. *Test (7):* installs with each option of the old script, with `HOME` of root.
- **V2. Wait for labs.** Templates and programs are moved or removed only when no daemon and no
  machine of the account runs. Otherwise it asks, for each lab by name, whether to stop it.
  Without a yes the new version is installed, and the rest is listed as left to do. Daemons can
  be below `/run/user/<uid>` and below `/tmp` (A11), and a lab daemon can be there without a
  supervisor. Both places are looked at. A supervisor without a lab stops without a question. *Test
  (7):* a running lab, with yes, with no, and without a terminal.
- **V3. Move templates, one version at a time.** At the old place stays a link for each version,
  because disks of labs, snapshots and frozen generations name the old path. The links
  stay until no disk of the account needs them. No disk is rewritten. Under the locks of
  both stores:
  - On one file system: set modes and group, make the link as `.moved-<version>`, rename
    the version into the shared store, rename the link into its place.
  - On two: copy into a staging folder of the shared store, compare the bytes, rename it
    into place, rename the old version to `.old-<version>`, put the link in its place,
    delete `.old-<version>`.

  The account agreed to the scripts of its own templates when it installed them, so the
  upgrade keeps this agreement (T4) for each version that it moves.

  One folder link for the whole store was not taken. It cannot be put in place while the
  folder is there, it fails as a whole, and it leaves no private store (S3). *Test (7):* a lab
  with a snapshot, a variant and a frozen generation starts before and after the move, on one
  file system and on two.
- **V4. A break.** `.moved-<version>` without the version: when the shared store has the
  version, the link goes into place, and otherwise it is deleted. When the shared store cannot
  be read, or is not mounted, both links stay until it can. `.old-<version>` without
  the version goes back, which each older version of vmlab does too. With it, it is deleted.
  A partial copy goes before the free space is measured.
  This runs at each start of the daemon and of the command. *Test (7):* kill after each step,
  then run again. No version is lost, and the lab starts.
- **V5. The same version is there already.** When the disks have the same bytes and the metadata
  says the same apart from times and sources, the own copy becomes a link. Otherwise it stays
  in the private store and goes on being used by this account (S3). The text names it. *Test
  (7):* two users, equal and different.
- **V6. Too little room.** On two file systems it prints the size and the free space before the
  question. It moves a version only when the free space is its size and 5 % more, and lists the rest. What
  is left works from the private store. S6 is the way to a larger disk. *Test (7):* a small
  file system.
- **V7. A store that is a link.** The command follows it and names the real folder in the
  question. Disks name the real path, so the links of V3 go there. Versions that belong to
  another account are not moved. That account has to run the command. *Test (7):* a link to an
  own folder, and to one of another account.
- **V8. Uses.** Stopped labs of older versions are in no list. So each moved version gets a mark
  with the reason "moved, use not known". `vmlab template uses --scan <folder>` finds labs
  below a folder, and then asks whether to drop this reason. The own account can still remove
  such a version, after a warning. *Test (7):* a stopped lab from before the upgrade keeps its
  template from removal by another member.
- **V9. Units.** As A7. *Test (7):* an account that used `vmlab server pair`.
- **V10. Old programs.** After a yes it removes the old vmlab, helper, port service, guest files
  and the link to config-weave, and only files that V1 found. Then it opens a login shell and
  says which vmlab runs there. When it is not `/usr/local/bin/vmlab`, it prints the path and
  the line that changes it. *Test (7):* `~/.local/bin` before `/usr/local/bin`, with yes and
  with no.
- **V11. A vmlab-hv that the user installed.** L3 makes vmlab use its own one. When `vmlab_hv` or
  `vmlab_hv_viewer` in the host configuration names another one, the command prints this one
  line of the file and asks whether to remove it. It prints nothing else of the file. The
  bundle itself is named and left. *Test (7):* both settings, and a bundle on `PATH`.

Programs and templates are two questions. No to one does not change the other. An account
that moves nothing uses its private store beside the shared one, so its labs go on.

## 11. Threat model of the shared store

| Who | Can | Cannot |
|---|---|---|
| A member | Read each shared template, with its logins. Add, change and delete templates, and so decide what runs in a guest of another member. Hold the lock and fill the disk | Read a host file of another member through a template (T1, T2). Run a script as another member without an agreement (T4). Learn the name or the place of a lab (U1). Open a tap of another member (G2). Change a program (section 1) |
| An account outside the group | See that the store exists | Read it, start the helper, or get a daemon from the unit |
| A published template | What it can today | More than today |
| A program in the account of a member | All that the member can, and ask the helper for taps | Change what root installs (I2) |

- **W1.** The group is for people who trust each other with their guests. vmlab gives no
  limits for each member and no roles. The manual says this on the page about the install.
  *Test (8):* the page has the sentence.
- **W2.** Who must not share templates sets `template_store` to an own folder, or stays out of
  the group and uses a store of their own in the same way. *Test (2):* S1.
- **W3.** Root follows no path in a home and no link in the shared store. Only the removal of
  the whole store runs there as root, and it does not follow links. *Test (6):* a link to a
  folder outside is still there after the removal, with its target.

## 12. What was tested for this design

In throwaway containers with Debian 13, Ubuntu 24.04 and 26.04, Fedora 44 and Arch, with
systemd 255 to 262:

- Two accounts on one folder: with umask 077 and no modes set, the other member can neither
  read nor delete. With the modes of M1 both work. A rename from a home keeps the old group.
- The device rules in the table of G3.
- With lingering, a new group does not reach the unit until `user@<uid>.service` starts again.
  `ConditionGroup` skips the unit until then. At a boot without a login it runs for the member
  and not for another lingering account.
- A unit in the home hides the one in `/usr/local/lib/systemd/user`. The scope of the supervisor
  survives a stop of the unit.
- The helper of v0.53.0-alpha as `root:vmlab` 0750 serves a member, and another account cannot
  start it.
- A disk with a snapshot on a variant reads the same data before and after V3. After a break
  between the two renames it does not open, and it does again when the link is in place.

What was proven with the finished code, in virtual machines of a vmlab lab with Debian 13,
Ubuntu 26.04, Fedora 44 and Arch, and in a container without systemd:

- One command on a clean machine, a restart, and the daemon of the member runs without a login.
  A member without root starts a container and an x86 VM on the fast path.
- The upgrade of an install in a home of v0.51.0-alpha and of v0.53.0-alpha with a lab and a
  snapshot, at a terminal and without one, and the same with a template folder that is a link to
  the one of another account (V7).
- Two members and an account outside of the group on one store, server mode, an update with the
  running labs of two accounts, and the removal.
- A daemon without a seat starts a VM with `gpu { mode = "virgl" }`: the group `render` is enough.

An online snapshot holds the identity of its machine, and the path of the firmware was part of
it. With the version in that path no online snapshot survived an update. The identity has the
place of an install in a home now, so the snapshots from before restore too. The attachment of
the NIC stays a part of it: after an upgrade that turns the fast path on, an online snapshot from
before restores with `fastpath = "off"` in the host configuration. The e2e scenario
`machine_install` takes a snapshot over an update.

Not tested: the move of a store of real size, WSL, and the passthrough of a whole GPU.
