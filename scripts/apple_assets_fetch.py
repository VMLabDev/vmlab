#!/usr/bin/env python3
"""Fetch, verify and link an Apple file of hv/apple-assets/MANIFEST.toml.

The `just apple-assets::fetch`, `::verify` and `::link` recipes (PRD §22.9).
The user runs them on their own machine (operator decision MD7): the file
comes from Apple straight to that machine, never through vmlab, a registry, a
release or CI (rule C2). Each command refuses to run when CI is set, and
`just ci::apple-assets` fails when a workflow or a gate recipe calls one.

The directory the files live in is hv/apple-assets/ of the checkout, or the
directory in VMLAB_APPLE_ASSETS when it is set. A file's place in it is the
manifest entry's `path`.

  fetch   free space first, then a download to <path>.part that resumes, a
          check of size and SHA-1 (and SHA-256 once the manifest has one),
          the rename to <path>, read-only, and its SHA-256 printed. A file
          already there and correct is left alone.
  verify  the same checks on a file already there (downloaded another way).
  link    a symbolic link from the manifest path of the checkout to the file
          in VMLAB_APPLE_ASSETS, for a machine with several checkouts.

Usage: apple_assets_fetch.py fetch|verify|link [NAME]
       [--manifest FILE] [--dir DIR] [--root CHECKOUT]
NAME is a manifest entry, restore-image by default.
"""

import argparse
import hashlib
import os
from pathlib import Path
import shutil
import stat
import sys
import urllib.error
import urllib.request

sys.path.insert(0, str(Path(__file__).resolve().parent))
import apple_assets  # noqa: E402

ENV_DIR = 'VMLAB_APPLE_ASSETS'
CHUNK = 1 << 20
# A read that stalls this long fails the download; a rerun resumes it.
STALL_SECONDS = 120


class Refusal(Exception):
    pass


def say(text):
    print(f'apple-assets: {text}', flush=True)


def entry_of(manifest, name):
    for entry in apple_assets.load_manifest(manifest):
        if entry['name'] == name:
            if not entry['version'] and '{version}' in entry['path']:
                raise Refusal(f'{name}: its version is open in the manifest')
            return entry
    raise Refusal(f'no manifest entry {name!r} in {manifest}')


def relative_path(entry):
    """The entry's path relative to the asset directory."""
    return apple_assets.asset_path(entry).removeprefix(apple_assets.ASSET_DIR + '/')


def asset_dir(root, given):
    if given:
        return Path(given)
    env = os.environ.get(ENV_DIR, '')
    if env:
        return Path(env)
    return Path(root) / apple_assets.ASSET_DIR


def digests(path):
    sha1 = hashlib.sha1()
    sha256 = hashlib.sha256()
    with open(path, 'rb') as file:
        while chunk := file.read(CHUNK):
            sha1.update(chunk)
            sha256.update(chunk)
    return sha1.hexdigest(), sha256.hexdigest()


def problems(path, entry):
    """What is wrong with the file at `path` for `entry` (an empty list when
    nothing is), and its SHA-256."""
    size = path.stat().st_size
    if entry['size'] and size != entry['size']:
        return [f'size {size}, the manifest says {entry["size"]}'], None
    sha1, sha256 = digests(path)
    found = []
    if entry['sha1'] and sha1 != entry['sha1']:
        found.append(f'SHA-1 {sha1}, the manifest says {entry["sha1"]}')
    if entry['sha256'] and sha256 != entry['sha256']:
        found.append(f'SHA-256 {sha256}, the manifest says {entry["sha256"]}')
    return found, sha256


def require_facts(entry):
    if not entry['size'] or not (entry['sha1'] or entry['sha256']):
        raise Refusal(f'{entry["name"]}: the manifest has no size and digest to check against')


def read_only(path):
    mode = path.stat().st_mode
    path.chmod(mode & ~(stat.S_IWUSR | stat.S_IWGRP | stat.S_IWOTH))


def verify(entry, directory):
    require_facts(entry)
    path = directory / relative_path(entry)
    if not path.is_file():
        raise Refusal(f'{path}: absent')
    found, sha256 = problems(path, entry)
    if found:
        raise Refusal(f'{path}: ' + '; '.join(found))
    say(f'{path}: size and digests match the manifest')
    print(f'sha256 {sha256}')
    return 0


def download(url, part, size):
    """Append the rest of `url` to `part`, which holds its first bytes."""
    have = part.stat().st_size if part.exists() else 0
    request = urllib.request.Request(url, headers={'User-Agent': 'vmlab-apple-assets'})
    if have:
        request.add_header('Range', f'bytes={have}-')
    try:
        response = urllib.request.urlopen(request, timeout=STALL_SECONDS)
    except urllib.error.HTTPError as error:
        if error.code == 416 and have == size:
            return
        if error.code == 416:
            part.unlink()
            say(f'{part}: the server refused to resume at byte {have}; starting over')
            return download(url, part, size)
        raise Refusal(f'{url}: HTTP {error.code} {error.reason}') from None
    except (urllib.error.URLError, OSError) as error:
        raise Refusal(f'{url}: {error}') from None
    with response:
        if have and response.status == 206:
            say(f'resuming at byte {have}')
            mode = 'ab'
        else:
            if have:
                say('the server does not resume; starting over')
            have = 0
            mode = 'wb'
        with open(part, mode) as out:
            try:
                while chunk := response.read(CHUNK):
                    out.write(chunk)
                    have += len(chunk)
                    if have > size:
                        break
            except OSError as error:
                raise Refusal(f'{url}: {error} after {have} bytes; run fetch again to resume') from None


def fetch(entry, directory):
    require_facts(entry)
    if not entry['url']:
        raise Refusal(f'{entry["name"]}: the manifest has no url')
    path = directory / relative_path(entry)
    part = path.with_name(path.name + '.part')
    if path.is_file():
        found, sha256 = problems(path, entry)
        if not found:
            say(f'{path}: already there and correct')
            print(f'sha256 {sha256}')
            return 0
        raise Refusal(f'{path}: already there and wrong (' + '; '.join(found)
                      + '); move it away and fetch again')
    path.parent.mkdir(parents=True, exist_ok=True)
    have = part.stat().st_size if part.exists() else 0
    if have > entry['size']:
        part.unlink()
        have = 0
    need = entry['size'] - have
    free = shutil.disk_usage(path.parent).free
    if free < need:
        raise Refusal(f'{path.parent}: {free} bytes free, the download needs {need}')
    say(f'downloading {entry["url"]} to {part}')
    download(entry['url'], part, entry['size'])
    got = part.stat().st_size
    if got < entry['size']:
        raise Refusal(f'{part}: {got} of {entry["size"]} bytes; run fetch again to resume')
    found, sha256 = problems(part, entry)
    if found:
        part.unlink()
        raise Refusal(f'{part}: ' + '; '.join(found) + '; removed it')
    part.rename(path)
    read_only(path)
    say(f'{path}: size and digests match the manifest')
    print(f'sha256 {sha256}')
    return 0


def link(entry, directory, root):
    target = (directory / relative_path(entry)).absolute()
    place = Path(root) / apple_assets.asset_path(entry)
    if target == place.absolute():
        raise Refusal(f'{ENV_DIR} is not set (or names the checkout): there is nothing to link')
    if not target.is_file():
        raise Refusal(f'{target}: absent; fetch it there first')
    if entry['size'] and target.stat().st_size != entry['size']:
        raise Refusal(f'{target}: size {target.stat().st_size}, the manifest says {entry["size"]}')
    if place.is_symlink():
        if Path(os.readlink(place)) == target:
            say(f'{place} -> {target}: already there')
            return 0
        place.unlink()
    elif place.exists():
        raise Refusal(f'{place}: a file is there; move it away first')
    place.parent.mkdir(parents=True, exist_ok=True)
    place.symlink_to(target)
    say(f'{place} -> {target}')
    return 0


def main(argv):
    parser = argparse.ArgumentParser(prog='apple_assets_fetch.py',
                                     description='Fetch, verify or link an Apple file of the manifest.')
    parser.add_argument('command', choices=('fetch', 'verify', 'link'))
    parser.add_argument('name', nargs='?', default='restore-image')
    parser.add_argument('--manifest', default=str(apple_assets.MANIFEST))
    parser.add_argument('--dir', default='', help=f'the asset directory (default: ${ENV_DIR}, '
                        f'else {apple_assets.ASSET_DIR} of the checkout)')
    parser.add_argument('--root', default=str(apple_assets.ROOT), help='the checkout')
    args = parser.parse_args(argv[1:])
    if os.environ.get('CI'):
        print('apple-assets: refused: CI is set, and no Apple file may be fetched in CI '
              '(PRD §22.9, rule C2)', file=sys.stderr)
        return 2
    try:
        entry = entry_of(args.manifest, args.name)
        directory = asset_dir(args.root, args.dir)
        if args.command == 'fetch':
            return fetch(entry, directory)
        if args.command == 'verify':
            return verify(entry, directory)
        return link(entry, directory, args.root)
    except (Refusal, ValueError) as error:
        print(f'apple-assets: {error}', file=sys.stderr)
        return 1


if __name__ == '__main__':
    sys.exit(main(sys.argv))
