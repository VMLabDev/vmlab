"""Firmware source archives enter the cache only after their digest matches.

Each firmware script downloads into `<name>.tmp`, checks the pinned sha256 and
only then moves the file into the cache, so a bad download never stays behind
to fail every later run (firmware review N5). A cached archive that fails its
digest is downloaded again. A fake `curl` on PATH stands in for the network.
"""

import hashlib
import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path

GUEST = Path(__file__).resolve().parents[1]
EDK2_SCRIPTS = ("build-ovmf.sh", "build-aavmf.sh", "build-riscv-virt.sh")

FAKE_CURL = """#!/usr/bin/env bash
set -euo pipefail
echo "curl $*" >> "$FAKE_CURL_LOG"
out=
while [ $# -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    *) shift ;;
  esac
done
[ -n "$out" ] || { echo "fake curl: no -o" >&2; exit 2; }
printf '%s' "$FAKE_CURL_BODY" > "$out"
"""


def function(script, name):
    """The text of one shell function of a script, from `name() {` to `}`."""
    text = (GUEST / script).read_text()
    match = re.search(r"^" + re.escape(name) + r"\(\) \{\n.*?^\}\n", text, re.M | re.S)
    if match is None:
        raise AssertionError(f"{script} has no function {name}")
    return match.group(0)


def sha256(body):
    return hashlib.sha256(body.encode()).hexdigest()


class Harness(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory(prefix="vmlab-fetch-test-")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.cache = self.root / "cache"
        self.cache.mkdir()
        bin_dir = self.root / "bin"
        bin_dir.mkdir()
        curl = bin_dir / "curl"
        curl.write_text(FAKE_CURL)
        curl.chmod(0o755)
        self.curl_log = self.root / "curl.log"
        self.env = dict(
            os.environ,
            PATH=f"{bin_dir}:{os.environ['PATH']}",
            FAKE_CURL_LOG=str(self.curl_log),
        )

    def curl_calls(self):
        return self.curl_log.read_text().splitlines() if self.curl_log.exists() else []

    def run_bash(self, script, body):
        path = self.root / "harness.sh"
        path.write_text("set -euo pipefail\n" + script)
        return subprocess.run(
            ["bash", str(path)],
            env=dict(self.env, FAKE_CURL_BODY=body),
            capture_output=True,
            text=True,
        )


class Edk2FetchTests(Harness):
    """`fetch` of the three edk2 builds (they share one body)."""

    def fetch(self, script, sha, body):
        harness = (
            f'CACHE="{self.cache}"\n'
            'die() { echo "error: $*" >&2; exit 1; }\n'
            'log() { echo "$*" >&2; }\n'
            + function(script, "fetch")
            + f'fetch edk2.tar.xz {sha} 0000\n'
        )
        return self.run_bash(harness, body)

    def test_bad_download_is_not_cached(self):
        for script in EDK2_SCRIPTS:
            with self.subTest(script=script):
                result = self.fetch(script, sha256("good"), "bad")
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("digest mismatch", result.stderr)
                self.assertEqual(sorted(p.name for p in self.cache.iterdir()), [])

    def test_good_download_is_cached(self):
        for script in EDK2_SCRIPTS:
            with self.subTest(script=script):
                (self.cache / "edk2.tar.xz").unlink(missing_ok=True)
                result = self.fetch(script, sha256("good"), "good")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual((self.cache / "edk2.tar.xz").read_text(), "good")
                self.assertFalse((self.cache / "edk2.tar.xz.tmp").exists())

    def test_bad_cached_archive_is_downloaded_again(self):
        for script in EDK2_SCRIPTS:
            with self.subTest(script=script):
                (self.cache / "edk2.tar.xz").write_text("stale")
                calls = len(self.curl_calls())
                result = self.fetch(script, sha256("good"), "good")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(len(self.curl_calls()), calls + 1)
                self.assertEqual((self.cache / "edk2.tar.xz").read_text(), "good")

    def test_good_cached_archive_is_not_downloaded(self):
        for script in EDK2_SCRIPTS:
            with self.subTest(script=script):
                (self.cache / "edk2.tar.xz").write_text("good")
                calls = len(self.curl_calls())
                result = self.fetch(script, sha256("good"), "bad")
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(len(self.curl_calls()), calls)


class DebFetchTests(Harness):
    """`fetch_deb` of fetch-firmware.sh."""

    def fetch(self, sha, body):
        harness = (
            f'CACHE_DIR="{self.cache}"\n'
            'MIRROR=https://mirror.invalid SNAPSHOT=https://snapshot.invalid\n'
            'die() { echo "error: $*" >&2; exit 1; }\n'
            'log() { echo "$*" >&2; }\n'
            'pool_dir() { echo "o/$1"; }\n'
            + function("fetch-firmware.sh", "fetch_deb")
            + f'fetch_deb ovmf 1.0 {sha}\n'
        )
        return self.run_bash(harness, body)

    def test_bad_download_is_not_cached(self):
        result = self.fetch(sha256("good"), "bad")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("sha256 mismatch", result.stderr)
        self.assertEqual(sorted(p.name for p in self.cache.iterdir()), [])

    def test_bad_cached_deb_is_downloaded_again(self):
        (self.cache / "ovmf_1.0_all.deb").write_text("stale")
        result = self.fetch(sha256("good"), "good")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(len(self.curl_calls()), 1)
        self.assertEqual((self.cache / "ovmf_1.0_all.deb").read_text(), "good")
        self.assertEqual(result.stdout.strip(), str(self.cache / "ovmf_1.0_all.deb"))


class SeabiosFetchTests(Harness):
    """build-seabios.sh, run from a copy so its cache is the test's own."""

    def setUp(self):
        super().setUp()
        self.guest = self.root / "guest"
        self.guest.mkdir()
        (self.guest / "build-seabios.sh").write_text((GUEST / "build-seabios.sh").read_text())
        self.cache = self.guest / ".cache/seabios"
        self.cache.mkdir(parents=True)

    def build(self, body):
        return subprocess.run(
            ["bash", str(self.guest / "build-seabios.sh")],
            env=dict(self.env, FAKE_CURL_BODY=body),
            capture_output=True,
            text=True,
        )

    def test_bad_download_is_not_cached(self):
        result = self.build("bad")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("digest mismatch", result.stderr)
        self.assertEqual(sorted(p.name for p in self.cache.iterdir()), [])

    def test_bad_cached_archive_is_removed_and_downloaded_again(self):
        archive = next(iter(re.findall(r"^VERSION=(\S+)$", (GUEST / "build-seabios.sh").read_text(), re.M)))
        (self.cache / f"seabios-{archive}.tar.gz").write_text("stale")
        result = self.build("still bad")
        self.assertNotEqual(result.returncode, 0)
        self.assertEqual(len(self.curl_calls()), 1)
        self.assertEqual(sorted(p.name for p in self.cache.iterdir()), [])


if __name__ == "__main__":
    unittest.main()
