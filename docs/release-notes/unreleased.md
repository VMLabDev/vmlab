# Unreleased

## Jarrah scripts and editor support

Use `.jrh` for new scripts. vmlab still runs the exact `.ws` or `.wscript`
file you name and warns once per local file on stderr. Scripts in pulled
templates produce no migration warning. First-boot scripts now carry their
imported files with them.

Run `vmlab jrhi` and list `vmlab.jrhi` in `jarrah.toml`. The old
`vmlab wscripti` command still writes `vmlab.wscripti`. Use `jarrah check`
and `jarrah lsp` from [Jarrah v0.4.0-alpha](https://github.com/Configweave/jarrah/releases/tag/v0.4.0-alpha).
The old wscript program cannot read the generated `type Vm = Machine` alias.

Check existing scripts for these changes in Jarrah 0.4.

- vmlab resolves imports within the entry file's directory tree. In the
  entry file, `use "../x.ws"` goes outside that tree and fails. Explicit
  paths must end in `.jrh`, `.wscript` or the entry file's extension.
  Rename `main.ws` and its `.ws` dependencies together and update each `use`.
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
