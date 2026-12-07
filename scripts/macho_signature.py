#!/usr/bin/env python3
"""Check that a thin 64-bit Mach-O carries a valid ad-hoc code signature.

The Apple-silicon kernel runs no unsigned arm64 code, so the merge bar checks
the macOS agent it cross-builds without any Apple tool: the architecture in
the header, an LC_CODE_SIGNATURE whose CodeDirectory is ad hoc, and every
code page hash in it against the file. Prints the identifier and the
deployment floor.

Usage: scripts/macho_signature.py <binary> --arch arm64|x86_64 [--identifier ID]
"""

import argparse
import hashlib
import struct
import sys

MH_MAGIC_64 = 0xFEEDFACF
CPU_TYPES = {"arm64": 0x0100000C, "x86_64": 0x01000007}
LC_CODE_SIGNATURE = 0x1D
LC_BUILD_VERSION = 0x32
CSMAGIC_EMBEDDED_SIGNATURE = 0xFADE0CC0
CSMAGIC_CODEDIRECTORY = 0xFADE0C02
CSSLOT_CODEDIRECTORY = 0
CS_ADHOC = 0x2
HASHES = {1: "sha1", 2: "sha256"}


class SignatureError(Exception):
    pass


def check(data, arch, identifier=None):
    """Return (identifier, minos) of a valid ad-hoc signed Mach-O, else raise."""
    if len(data) < 32:
        raise SignatureError("too short for a Mach-O header")
    magic, cputype, _sub, _ftype, ncmds, _size, _flags, _res = struct.unpack_from("<IiiIIIII", data)
    if magic != MH_MAGIC_64:
        raise SignatureError(f"not a thin 64-bit Mach-O (magic {magic:#x})")
    if cputype != CPU_TYPES[arch]:
        raise SignatureError(f"cputype {cputype:#x} is not {arch}")
    sig = None
    minos = None
    off = 32
    for _ in range(ncmds):
        cmd, cmdsize = struct.unpack_from("<II", data, off)
        if cmdsize < 8:
            raise SignatureError(f"load command at {off} has size {cmdsize}")
        if cmd == LC_CODE_SIGNATURE:
            sig = struct.unpack_from("<II", data, off + 8)
        elif cmd == LC_BUILD_VERSION:
            _platform, raw = struct.unpack_from("<II", data, off + 8)
            minos = f"{raw >> 16}.{(raw >> 8) & 0xFF}.{raw & 0xFF}"
        off += cmdsize
    if sig is None:
        raise SignatureError("no LC_CODE_SIGNATURE: the binary is unsigned")
    dataoff, datasize = sig
    blob = data[dataoff : dataoff + datasize]
    if len(blob) != datasize or datasize < 12:
        raise SignatureError("the signature runs past the end of the file")
    smagic, _slen, count = struct.unpack_from(">III", blob)
    if smagic != CSMAGIC_EMBEDDED_SIGNATURE:
        raise SignatureError(f"signature magic {smagic:#x} is not an embedded signature")
    cd_off = None
    for i in range(count):
        stype, soff = struct.unpack_from(">II", blob, 12 + 8 * i)
        if stype == CSSLOT_CODEDIRECTORY:
            cd_off = soff
    if cd_off is None:
        raise SignatureError("the signature has no CodeDirectory")
    cd = blob[cd_off:]
    (cmagic, _clen, _version, flags, hash_off, ident_off, _nspecial, ncode, code_limit,
     hash_size, hash_type, _platform, page_log2) = struct.unpack_from(">IIIIIIIIIBBBB", cd)
    if cmagic != CSMAGIC_CODEDIRECTORY:
        raise SignatureError(f"CodeDirectory magic {cmagic:#x}")
    if not flags & CS_ADHOC:
        raise SignatureError(f"CodeDirectory flags {flags:#x} are not ad hoc")
    if hash_type not in HASHES:
        raise SignatureError(f"unknown hash type {hash_type}")
    if code_limit != dataoff:
        raise SignatureError(f"the signature covers {code_limit} bytes, the code ends at {dataoff}")
    page = 1 << page_log2
    if ncode != (code_limit + page - 1) // page:
        raise SignatureError(f"{ncode} code slots for {code_limit} bytes in pages of {page}")
    for i in range(ncode):
        want = cd[hash_off + i * hash_size : hash_off + (i + 1) * hash_size]
        got = hashlib.new(HASHES[hash_type], data[i * page : min((i + 1) * page, code_limit)]).digest()
        if got[:hash_size] != want:
            raise SignatureError(f"code page {i} does not match its hash")
    end = cd.index(b"\0", ident_off)
    ident = cd[ident_off:end].decode()
    if identifier is not None and ident != identifier:
        raise SignatureError(f"identifier {ident!r} is not {identifier!r}")
    return ident, minos


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("binary")
    ap.add_argument("--arch", required=True, choices=sorted(CPU_TYPES))
    ap.add_argument("--identifier")
    args = ap.parse_args()
    with open(args.binary, "rb") as f:
        data = f.read()
    try:
        ident, minos = check(data, args.arch, args.identifier)
    except (SignatureError, struct.error, ValueError) as e:
        print(f"macho-signature: {args.binary}: {e}", file=sys.stderr)
        return 1
    print(f"macho-signature: {args.binary}: {args.arch}, ad hoc, identifier {ident}, macOS {minos or 'unknown'}+")
    return 0


if __name__ == "__main__":
    sys.exit(main())
