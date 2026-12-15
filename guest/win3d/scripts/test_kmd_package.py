"""Check the package preflight without a signing certificate or a Windows build."""
import hashlib
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

WIN3D = Path(__file__).resolve().parents[1]


class Package(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.script = self.root / 'build/package/build.sh'
        self.script.parent.mkdir(parents=True)
        shutil.copyfile(WIN3D / 'build/package/build.sh', self.script)
        (self.root / 'installer').mkdir()
        (self.root / 'installer/VERSION').write_text('1')
        kmd = self.root / 'out/kmd'
        (kmd / 'x64').mkdir(parents=True)
        (kmd / 'viogpu3d_x64_wow64.inf.template').touch()
        for name in ('vgpusrv.exe', 'viogpuap.exe'):
            (kmd / 'x64' / name).touch()
        self.image = kmd / 'x64/viogpu3d.sys'
        self.image.write_bytes(b'driver')
        self.info = kmd / 'BUILDINFO'
        self.hash_line = f'sha256 {hashlib.sha256(self.image.read_bytes()).hexdigest()}  ./x64/viogpu3d.sys\n'

    def preflight(self):
        result = subprocess.run(['bash', self.script], text=True, capture_output=True,
                                env=dict(os.environ, WIN3D_SIGNING_DIR=str(self.root / 'unused')))
        self.assertEqual(result.returncode, 1)
        return result.stderr

    def test_trace_or_ambiguous_build_rejected(self):
        self.assertIn('BUILDINFO', self.preflight())
        for mode in ('trace_build 1\n', '', 'trace_build 0\ntrace_build 1\n', 'trace_build unknown\n'):
            with self.subTest(mode=mode):
                self.info.write_text(mode + self.hash_line)
                self.assertIn('invalid KMD BUILDINFO', self.preflight())

    def test_only_matching_release_reaches_signing_prerequisites(self):
        self.info.write_text('trace_build 0\n' + self.hash_line)
        self.assertIn('missing test-signing certificate', self.preflight())
        self.image.write_bytes(b'other build')
        self.assertIn('differs from BUILDINFO', self.preflight())
