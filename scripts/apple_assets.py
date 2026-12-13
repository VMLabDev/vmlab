#!/usr/bin/env python3
"""What an Apple file looks like, and the manifest of hv/apple-assets/.

No file licensed by Apple may be in the repository, a release or CI (PRD
§22.9, rules C2 and C3). This module is the one definition, for Python, of how
vmlab recognises one: by extension, by container signature, or by the size
and sha256 that hv/apple-assets/MANIFEST.toml records. scripts/
check_apple_assets.py applies it to the tracked files and
scripts/release-assets.py to the release assets. src/template/apple_assets.rs
is the same rule for `vmlab template push`.
"""

import hashlib
import io
from pathlib import Path, PurePosixPath
import tarfile
import tomllib
import unittest
import zipfile

ROOT = Path(__file__).resolve().parent.parent
ASSET_DIR = 'hv/apple-assets'
MANIFEST = ROOT / ASSET_DIR / 'MANIFEST.toml'
TRACKED = ('.gitignore', 'MANIFEST.toml', 'README.md')
EXTENSIONS = ('.ipsw', '.im4p', '.img4', '.im4m', '.trustcache')
FIELDS = {'name': str, 'file': str, 'source': str, 'path': str, 'version': str,
          'stage': str, 'size': int, 'sha256': str, 'url': str, 'sha1': str}
STAGES = ('template build', 'boot')
# The IA5String tags that open an Image4 container: an IMG4, its payload
# (IM4P), its manifest (IM4M) and its restore info (IM4R).
IMAGE4_TAGS = (b'IMG4', b'IM4P', b'IM4M', b'IM4R')
# An IPSW is a zip archive with these at its top.
IPSW_MEMBERS = ('BuildManifest.plist', 'Restore.plist')
HEAD = 64
TAIL = 512


def load_manifest(path=MANIFEST):
    """The manifest's entries, refused with ValueError when malformed."""
    try:
        data = tomllib.loads(Path(path).read_text())
    except (OSError, tomllib.TOMLDecodeError) as error:
        raise ValueError(f'{path}: {error}') from None
    if data.get('schema') != 1:
        raise ValueError(f'{path}: schema must be 1')
    entries = data.get('asset')
    if not isinstance(entries, list) or not entries:
        raise ValueError(f'{path}: no [[asset]] entry')
    names = set()
    for index, entry in enumerate(entries):
        where = f'{path}: asset {index + 1}'
        if set(entry) != set(FIELDS):
            raise ValueError(f'{where}: fields must be exactly {", ".join(sorted(FIELDS))}')
        for field, kind in FIELDS.items():
            if type(entry[field]) is not kind:
                raise ValueError(f'{where}: {field} must be a {kind.__name__}')
        for field in ('name', 'file', 'source', 'path'):
            if not entry[field].strip():
                raise ValueError(f'{where}: {field} is empty')
        if entry['name'] in names:
            raise ValueError(f'{where}: name {entry["name"]!r} appears twice')
        names.add(entry['name'])
        parts = entry['path'].split('/')
        if entry['path'].startswith('/') or '..' in parts or '' in parts:
            raise ValueError(f'{where}: path must be relative, under {ASSET_DIR}/')
        if not entry['version'] and '{version}' not in entry['path']:
            raise ValueError(f'{where}: an open version needs {{version}} in the path')
        if entry['stage'] not in STAGES:
            raise ValueError(f'{where}: stage must be one of {", ".join(STAGES)}')
        if entry['size'] < 0:
            raise ValueError(f'{where}: size must not be negative')
        for field, digits in (('sha256', 64), ('sha1', 40)):
            sha = entry[field]
            if sha and (len(sha) != digits or any(c not in '0123456789abcdef' for c in sha)):
                raise ValueError(f'{where}: {field} must be {digits} lower-case hex digits')
    return entries


def asset_path(entry):
    """The entry's path relative to the repository, `{version}` filled
    (or left, while the version is open)."""
    path = entry['path']
    if entry['version']:
        path = path.replace('{version}', entry['version'])
    return f'{ASSET_DIR}/{path}'


def require(name, manifest=MANIFEST, root=ROOT):
    """The file of manifest entry `name`, or a unittest skip naming the path
    where the user puts it. Tests that need an Apple file start with this."""
    for entry in load_manifest(manifest):
        if entry['name'] == name:
            path = Path(root) / asset_path(entry)
            if '{version}' in entry['path'] and not entry['version']:
                raise unittest.SkipTest(f'needs the Apple file {asset_path(entry)} '
                                        '(its version is open, QM1)')
            if not path.is_file():
                raise unittest.SkipTest(f'needs the Apple file {asset_path(entry)}, absent')
            return path
    raise ValueError(f'no manifest entry {name!r}')


def image4_tag(head):
    """The Image4 tag a DER SEQUENCE opening `head` carries, or None."""
    if len(head) < 2 or head[0] != 0x30:
        return None
    length = head[1]
    offset = 2
    if length & 0x80:
        count = length & 0x7f
        if not 1 <= count <= 4:
            return None
        offset += count
    if head[offset:offset + 2] != b'\x16\x04':
        return None
    tag = head[offset + 2:offset + 6]
    return tag if tag in IMAGE4_TAGS else None


def signature(head, tail):
    """Which Apple container `head` (the first bytes of a file) and `tail`
    (its last 512) are, or None."""
    tag = image4_tag(head)
    if tag:
        return f'an {tag.decode()} container'
    # UDIF: a disk image ends in a 512-byte trailer opening with `koly`.
    if len(tail) >= TAIL and tail[-TAIL:-TAIL + 4] == b'koly':
        return 'an Apple disk image (UDIF)'
    if head[32:36] == b'NXSB':
        return 'an APFS container'
    return None


def is_ipsw(file):
    """Whether the seekable binary `file` is a zip archive with an IPSW's
    manifest at its top."""
    try:
        with zipfile.ZipFile(file) as archive:
            return any(name in IPSW_MEMBERS for name in archive.namelist())
    except (zipfile.BadZipFile, OSError, ValueError):
        return False


# The mark file of a template made from the user's Apple files (phase
# macos-m1, A3; APPLE_DERIVED_FILE of src/template/store.rs): a release
# that carries one carries such a template.
APPLE_DERIVED = 'apple-derived'


def name_refusal(name):
    lower = name.lower()
    for extension in EXTENSIONS:
        if lower.endswith(extension):
            return f'has the Apple extension {extension}'
    if PurePosixPath(name).name == APPLE_DERIVED:
        return 'is the mark of a template made from Apple files (apple-derived)'
    return None


def content_refusal(head, tail, size, sha256, entries):
    """Why bytes with this head, tail and size are an Apple file, or None.
    `sha256` is a callable, asked only when a manifest entry's size matches."""
    found = signature(head, tail)
    if found:
        return f'is {found}'
    for entry in entries:
        if entry['sha256'] and entry['size'] == size and sha256() == entry['sha256']:
            return f'is the manifest entry {entry["name"]} ({asset_path(entry)})'
    return None


def file_digest(path):
    with open(path, 'rb') as file:
        return hashlib.file_digest(file, 'sha256').hexdigest()


def file_refusal(path, entries, name=None):
    """Why the regular file at `path` (named `name`) is an Apple file, or None."""
    path = Path(path)
    why = name_refusal(name or path.name)
    if why:
        return why
    size = path.stat().st_size
    with path.open('rb') as file:
        head = file.read(HEAD)
        if size > TAIL:
            file.seek(size - TAIL)
        tail = file.read(TAIL)
        if head[:2] == b'PK':
            file.seek(0)
            if is_ipsw(file):
                return 'is an IPSW archive'
    return content_refusal(head, tail, size, lambda: file_digest(path), entries)


def tar_refusals(path, entries):
    """(member, why) for each Apple file in the tar archive at `path`. Each
    member is read once, in order."""
    found = []
    with tarfile.open(path, 'r|*') as archive:
        for member in archive:
            if not member.isfile():
                continue
            why = name_refusal(member.name)
            if not why:
                data = archive.extractfile(member)
                head = b''
                tail = b''
                digest = hashlib.sha256()
                spool = io.BytesIO() if member.size <= 64 << 20 else None
                while chunk := data.read(1 << 20):
                    if len(head) < HEAD:
                        head += chunk[:HEAD - len(head)]
                    tail = (tail + chunk)[-TAIL:]
                    digest.update(chunk)
                    if spool is not None:
                        spool.write(chunk)
                if spool is not None and head[:2] == b'PK' and is_ipsw(spool):
                    why = 'is an IPSW archive'
                else:
                    why = content_refusal(head, tail, member.size, digest.hexdigest, entries)
            if why:
                found.append((member.name, why))
    return found


def release_refusals(paths, entries):
    """(name, why) for each release asset that is or carries an Apple file."""
    found = []
    for path in paths:
        path = Path(path)
        why = file_refusal(path, entries)
        if why:
            found.append((path.name, why))
        elif tarfile.is_tarfile(path):
            found.extend((f'{path.name}:{member}', why)
                         for member, why in tar_refusals(path, entries))
    return found
