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
lab's `.vmlab` cache, never into the checkout. vmlab writes one thing into
this directory: the keys of the encrypted images of a restore image, in the
folder `keys` beside it (below).

## The manifest

Each `[[asset]]` of `MANIFEST.toml` gives the file's `name`, what it is
(`file`), where the user gets it (`source`), where the user puts it (`path`,
relative to this directory), the `stage` that reads it, its `size`,
`sha256` and `sha1` as facts once they are known, and the `url` the fetch
recipe downloads it from.

The version is 13.5 (MD1). A later version is a new entry: the restore image
of 27.3.1 is `restore-image-27.3.1`, and each recipe below takes it by that
name. No template build takes it yet.

## The keys of encrypted images

The system image and the OS cryptex in the restore image of 27.3.1 are Apple
Encrypted Archives. The disk composer (`src/template/archive_key.rs`) makes one
HTTPS request to Apple's public key server for the key of each, follows its
redirect to a download server of Apple, with no account
and nothing about the machine, and keeps the key in `keys` beside the restore
image (the folder has the mode 700, a key 600). A later build reads it from
there. A key is an Apple file under rule C2: it never leaves this directory.

## Fetching the files

The user fetches the files on their own machine (MD7):

- `just apple-assets::fetch` downloads an entry from its `url` (the restore
  image by default). It checks the free space first, downloads to
  `<path>.part` and resumes it when run again, checks the `size` and `sha1`
  (and the `sha256` once the manifest records one), renames the file to its
  `path`, makes it read-only and prints its SHA-256. A file already there
  and correct is left alone.
- `just apple-assets::verify` checks a file already there, downloaded
  another way.
- `just apple-assets::link` links the manifest path of this checkout to the
  file in `VMLAB_APPLE_ASSETS`, for a machine with several checkouts.

The files go to this directory, or to the directory in `VMLAB_APPLE_ASSETS`
when it is set. The recipes refuse to run when `CI` is set, and no workflow
or gate recipe calls them (C2). The size and SHA-1 of the 13.5 restore image
come from api.ipsw.me, not from Apple directly. The work is
`scripts/apple_assets_fetch.py`, whose tests run it against a local HTTP
server with made-up bytes.

## The check

`just ci::apple-assets` runs `scripts/check_apple_assets.py` after its own
tests. It fails when:

1. `git ls-files hv/apple-assets` lists anything but the three tracked files,
   or a path of the manifest is not ignored;
2. a tracked file anywhere in the repository has an Apple container signature
   (an IMG4, IM4P or IM4M header, an IPSW archive, an Apple disk image) or the
   extension `.ipsw`, `.im4p`, `.img4`, `.im4m` or `.trustcache`;
3. the manifest is malformed, a workflow caches this directory, or the manual
   or PRD §22.9 does not name a path of the manifest;
4. a workflow or a gate recipe calls `apple-assets::fetch`, `::verify` or
   `::link`, or the script behind them does not refuse under `CI`.

`scripts/release-assets.py prepare` refuses a release asset that is, or
carries, such a file, and `vmlab template push` refuses a template that holds
one. Both also refuse a file whose size and `sha256` match a manifest entry.

A test that needs an Apple file looks for it at its manifest path and skips
when it is absent, with a message that names that path
(`apple_assets.require` in `scripts/apple_assets.py`). Tests of the check use
made-up bytes with the header magic, never a real Apple file.
