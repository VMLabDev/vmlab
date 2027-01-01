# Unreleased

## One install for the machine

Run `curl -fsSL https://vmlab.io/install.sh | sh -s -- --pre` as your
normal account. The installer uses sudo and installs, updates and removes
vmlab and the matching vmlab-hv bundle together. Both use the same signed
checksum list. Each install and update sets CAP_BPF and CAP_NET_ADMIN on
vmlab-fastpath automatically unless you pass `--no-fastpath`. If the
host lacks support the installer warns and networking uses the userspace
path. Each tap belongs to the account that requested it.

Restart to apply membership in `vmlab` and the device groups. Run
`vmlab doctor` without sudo. Each user has a systemd user service or,
without systemd, a daemon started on demand. To add another account use
`--user NAME` alone. Members can read, replace and delete each other's
templates in `/var/lib/vmlab/templates`. Add only people you trust with
your guests. Labs, host settings and private templates stay per account.
After updates, `vmlab daemon stop` stops your labs so the next command
can start the new build. Use `--uninstall` for removal.

## Upgrade of an older install

The same command also upgrades an install in your home, from 0.51.0-alpha on.
Nothing of yours is moved or removed, and no lab is stopped, without a yes.

- The installer ends with `vmlab account upgrade`, which runs as your account.
  It asks whether to move your templates into the shared store, and whether to
  remove the older programs and guest files. Each other user with an older
  vmlab runs it once, without `sudo`, after you added the account.
- Labs, snapshots and worktree labs of the older version start before and after
  the move. Each moved template leaves a link at its old place.
- Without a terminal the upgrade moves and removes nothing, and prints what is
  left to do.
- If `vmlab_hv` or `vmlab_hv_viewer` in your host configuration names another
  vmlab-hv than the installed one, the upgrade asks whether to delete that line.
- `vmlab template uses --scan <folder>` finds the labs that you had before the
  upgrade. Until then vmlab keeps each moved template from removal by other
  users.
- From a version before 0.51.0-alpha, install 0.53.0-alpha first. The installer
  prints the steps.
- `vmlab doctor` starts vmlab-hv once and names each shared library that the
  computer does not have.

## Jarrah scripts and editor support

Use `.jrh` for new scripts. vmlab still runs the exact `.ws` or `.wscript`
file you name and warns once per local file on stderr. Scripts in pulled
templates produce no migration warning.

Run `vmlab jrhi` and list `vmlab.jrhi` in `jarrah.toml`. The old
`vmlab wscripti` command still writes `vmlab.wscripti`. Use `jarrah check`
and `jarrah lsp` from [Jarrah v0.4.1-alpha](https://github.com/Configweave/jarrah/releases/tag/v0.4.1-alpha).
The old wscript program cannot read the generated `type Vm = Machine` alias.

Check existing scripts for these changes in Jarrah 0.4.

- In `fmt`, doubled braces are literal. Use `fmt("{}", x)` to print a
  value. Passing `x` with only `"{{}}"` gives E0239.
- Repeating a method in one trait implementation gives E0205.
- Assignments and operators read operands left to right. If `s` is `"b"`,
  assigning `"a{s}c"` to it now yields `"abc"`.
- List searches (`any`, `all`, `find`, `position`, `count`, `contains`,
  `index_of`) see mutations by callbacks and equality methods. Search a
  copy if the callback keeps appending items.
- More than 32 nested calls from native code back into scripts cause
  stack overflow. This includes list callbacks and custom comparisons.
- E0280 limits a function to 65,535 registers and a type or trait to
  65,535 members. Build large literals in a loop. For E0281, simplify
  a complex `match` or add a catch-all arm.
- `pad_left` and `pad_right` fail above 64 MiB of output.
