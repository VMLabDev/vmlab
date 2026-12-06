# hv/apple-assets: the Apple files a user supplies

macOS on vmlab-hv's apple-m1 machine (board J274, PRD §22.9) needs files
that Apple licenses. vmlab may not carry them. This directory is the one place
where a user puts them, and git ignores everything in it except three files:
this README, `MANIFEST.toml` and `.gitignore`.

## The rules

- **C2.** No file licensed by Apple is in this repository, in a template in
  a registry, in a release, or in CI. That includes CI caches: no workflow
  caches this directory.
- **C3.** `MANIFEST.toml` names each Apple file that a build or boot needs,
  where the user gets it, and the path under this directory where the user
  puts it. git ignores those paths, and `just ci::apple-assets` (a step of
  `just ci::check`) fails when an Apple file is tracked.
- **RA3.** The vmlab build needs no Apple file. `cargo build`, `just build`,
  the guest bundle and a release build read nothing from this directory.

vmlab reads what it needs from here at template build or at boot, into the
lab's `.vmlab` cache, never into the checkout. Nothing vmlab writes lands in
this directory.

## The manifest

Each `[[asset]]` of `MANIFEST.toml` gives the file's `name`, what it is
(`file`), where the user gets it (`source`), where the user puts it (`path`,
relative to this directory), the `stage` that reads it, and its `size` and
`sha256` as facts once they are known.

The macOS version is open until the operator answers QM1. Until then each
entry has `version = ""`, its `path` holds `{version}` in its place, and
`size` and `sha256` are unknown (`0` and `""`). When QM1 is answered, fill
`version`, then `size` and `sha256` from the file the user got, and add an
entry for each further file the design names.

## The check

`just ci::apple-assets` runs `scripts/check_apple_assets.py` after its own
tests. It fails when:

1. `git ls-files hv/apple-assets` lists anything but the three tracked files,
   or a path of the manifest is not ignored;
2. a tracked file anywhere in the repository has an Apple container signature
   (an IMG4, IM4P or IM4M header, an IPSW archive, an Apple disk image) or the
   extension `.ipsw`, `.im4p`, `.img4`, `.im4m` or `.trustcache`;
3. the manifest is malformed, a workflow caches this directory, or the manual
   or PRD §22.9 does not name a path of the manifest.

`scripts/release-assets.py prepare` refuses a release asset that is, or
carries, such a file, and `vmlab template push` refuses a template that holds
one. Both also refuse a file whose size and `sha256` match a manifest entry.

A test that needs an Apple file looks for it at its manifest path and skips
when it is absent, with a message that names that path
(`apple_assets.require` in `scripts/apple_assets.py`). Tests of the check use
made-up bytes with the header magic, never a real Apple file.
