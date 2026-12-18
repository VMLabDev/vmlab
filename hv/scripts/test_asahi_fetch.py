"""asahi_fetch of asahi-fetch.sh: a stage reuses the pinned download of a sibling stage."""

import hashlib
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("asahi-fetch.sh")


class AsahiFetchTest(unittest.TestCase):
    def setUp(self):
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.bin = self.root / "bin"
        self.bin.mkdir()
        # A curl that fails like GitHub's rate limit and leaves a mark.
        curl = self.bin / "curl"
        curl.write_text('#!/bin/sh\ntouch "$CURL_MARK"\necho "curl: (22) The requested URL returned error: 429" >&2\nexit 22\n')
        curl.chmod(0o755)
        self.mark = self.root / "curl-called"
        self.cache = self.root / "asahi-g1"
        self.data = b"pinned source\n"
        self.sum = hashlib.sha256(self.data).hexdigest()

    def fetch(self, stage):
        target = self.cache / stage / "linux.tar.gz"
        target.parent.mkdir(parents=True, exist_ok=True)
        env = dict(os.environ, PATH=f"{self.bin}:{os.environ['PATH']}", CURL_MARK=str(self.mark))
        result = subprocess.run(
            ["bash", "-c", 'set -eu; source "$1"; asahi_fetch https://example.invalid/x "$2" "$3"', "-",
             str(SCRIPT), str(target), self.sum],
            env=env, capture_output=True, text=True)
        return result, target

    def test_reuses_a_verified_sibling_copy_without_download(self):
        (self.cache / "linux-gz11").mkdir(parents=True)
        (self.cache / "linux-gz11" / "linux.tar.gz").write_bytes(self.data)
        result, target = self.fetch("linux-gz22")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(target.read_bytes(), self.data)
        self.assertFalse(self.mark.exists(), "curl ran although a sibling held the pinned file")

    def test_a_sibling_with_another_sum_is_not_used(self):
        (self.cache / "linux-gz11").mkdir(parents=True)
        (self.cache / "linux-gz11" / "linux.tar.gz").write_bytes(b"something else\n")
        result, target = self.fetch("linux-gz22")
        self.assertNotEqual(result.returncode, 0)
        self.assertTrue(self.mark.exists())
        self.assertFalse(target.exists())

    def test_a_verified_file_in_place_is_kept(self):
        (self.cache / "linux-gz22").mkdir(parents=True)
        (self.cache / "linux-gz22" / "linux.tar.gz").write_bytes(self.data)
        result, target = self.fetch("linux-gz22")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(self.mark.exists())


if __name__ == "__main__":
    unittest.main()
