"""Console helper launches in win3d and the Windows indirect display service."""
import hashlib
from pathlib import Path
import subprocess
import tempfile
import unittest

from test_kmd_submit_bounds import compiler

WIN3D = Path(__file__).resolve().parents[1]
DISPLAY = WIN3D.parent / 'vdisplay-windows'


class HelperIdentity(unittest.TestCase):
    def test_resolution_helper(self):
        root = WIN3D / 'patches/kmd'
        name = 'kmd-session-user.patch'
        self.assertIn(name, (root / 'series').read_text().splitlines())
        patch = (root / name).read_bytes()
        # Reconstruct the original CRLF lines 126-172 of the pinned Session.cpp.
        lines = patch.split(b'@@\n', 1)[1].splitlines(keepends=True)
        old = b''.join(line[1:] for line in lines if line.startswith((b' ', b'-')))
        self.assertEqual(hashlib.sha256(old).hexdigest(),
                         'aee8ab24805440b83a4e45f072a93230f99f5cb4d00cee101e60c31a741418bc')
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp) / 'viogpu/viogpusc/Session.cpp'
            source.parent.mkdir(parents=True)
            source.write_bytes(b'\r\n' * 125 + old + b'\r\n' * 20)
            subprocess.run(['patch', '-p1', '--batch', '--fuzz=0'], cwd=tmp,
                           input=patch, check=True)
            body = source.read_text()
        self.assertIn('WTSQueryUserToken(m_SessionInfo.SessionId, &m_hToken)', body)
        self.assertNotIn('TokenLinkedToken', body)
        self.assertIn('CreateEnvironmentBlock(&m_lpvEnv, m_hToken, FALSE)', body)
        self.assertIn('CreateProcessAsUser(m_hToken,', body)

    def test_display_helper(self):
        source = (DISPLAY / 'install.cpp').read_text()
        launch = source[source.index('static DWORD start_console'):source.index('static DWORD activate_console')]
        self.assertNotIn('OpenProcessToken', launch)
        self.assertNotIn('SetTokenInformation', launch)
        self.assertNotIn('OpenInputDesktop', source)
        self.assertIn('(A;;0x00100000;;;IU)', source)
        cxx = compiler()
        if not cxx:
            self.skipTest('no C++ compiler')
        with tempfile.TemporaryDirectory() as tmp:
            exe = Path(tmp) / 'launch'
            (Path(tmp) / 'launch.inc').write_text(launch)
            subprocess.run([cxx, '-std=c++17', '-I', tmp,
                            WIN3D / 'tests/kmd/display_helper_test.cpp', '-o', exe], check=True)
            subprocess.run([exe], check=True)
