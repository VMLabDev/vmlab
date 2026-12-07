"""Tests for macho_signature.py on Mach-O files made up here, not built by any Apple tool."""

import hashlib
import struct
import unittest

import macho_signature as ms

PAGE_LOG2 = 12


def signed_macho(cputype=ms.CPU_TYPES["arm64"], flags=ms.CS_ADHOC, ident=b"dev.vmlab.agent"):
    """A header, LC_BUILD_VERSION and LC_CODE_SIGNATURE, a page and a half of code, then the signature."""
    build = struct.pack("<IIIIII", ms.LC_BUILD_VERSION, 24, 1, 11 << 16, 0, 0)
    code_sig_size = 16
    header = struct.pack("<IiiIIIII", ms.MH_MAGIC_64, cputype, 0, 2, 2, len(build) + code_sig_size, 0, 0)
    body_len = 4096 + 2048
    code_limit = len(header) + len(build) + code_sig_size + body_len
    nslots = (code_limit + 4095) // 4096
    hash_off = 44 + len(ident) + 1
    cd_len = hash_off + 32 * nslots
    sb_len = 12 + 8 + cd_len
    code_sig = struct.pack("<IIII", ms.LC_CODE_SIGNATURE, code_sig_size, code_limit, sb_len)
    code = header + build + code_sig + bytes(range(256)) * (body_len // 256)
    assert len(code) == code_limit
    hashes = b"".join(hashlib.sha256(code[i * 4096 : (i + 1) * 4096]).digest() for i in range(nslots))
    cd = struct.pack(">IIIIIIIIIBBBBI", ms.CSMAGIC_CODEDIRECTORY, cd_len, 0x20400, flags, hash_off, 44, 0,
                     nslots, code_limit, 32, 2, 0, PAGE_LOG2, 0) + ident + b"\0" + hashes
    superblob = struct.pack(">IIIII", ms.CSMAGIC_EMBEDDED_SIGNATURE, sb_len, 1, ms.CSSLOT_CODEDIRECTORY, 20) + cd
    return bytearray(code + superblob)


class MachoSignatureTest(unittest.TestCase):
    def test_a_valid_ad_hoc_signature_passes(self):
        ident, minos = ms.check(bytes(signed_macho()), "arm64", "dev.vmlab.agent")
        self.assertEqual(ident, "dev.vmlab.agent")
        self.assertEqual(minos, "11.0.0")

    def test_the_wrong_architecture_is_refused(self):
        with self.assertRaisesRegex(ms.SignatureError, "not arm64"):
            ms.check(bytes(signed_macho(cputype=ms.CPU_TYPES["x86_64"])), "arm64")

    def test_a_changed_code_page_is_refused(self):
        data = signed_macho()
        data[200] ^= 0xFF
        with self.assertRaisesRegex(ms.SignatureError, "code page 0"):
            ms.check(bytes(data), "arm64")

    def test_a_signature_that_is_not_ad_hoc_is_refused(self):
        with self.assertRaisesRegex(ms.SignatureError, "not ad hoc"):
            ms.check(bytes(signed_macho(flags=0)), "arm64")

    def test_another_identifier_is_refused_when_one_is_asked_for(self):
        data = bytes(signed_macho(ident=b"vmlab-agent"))
        self.assertEqual(ms.check(data, "arm64")[0], "vmlab-agent")
        with self.assertRaisesRegex(ms.SignatureError, "identifier"):
            ms.check(data, "arm64", "dev.vmlab.agent")

    def test_an_unsigned_binary_is_refused(self):
        header = struct.pack("<IiiIIIII", ms.MH_MAGIC_64, ms.CPU_TYPES["arm64"], 0, 2, 0, 0, 0, 0)
        with self.assertRaisesRegex(ms.SignatureError, "unsigned"):
            ms.check(header + bytes(64), "arm64")


if __name__ == "__main__":
    unittest.main()
