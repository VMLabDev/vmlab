"""Exercise the cursor upload before and after #2653 without the WDK."""
import subprocess
import tempfile
import unittest
from pathlib import Path

from test_kmd_submit_bounds import compiler

ROOT = Path(__file__).resolve().parents[1]
PATCHES = ROOT / 'patches/kmd'
FIX = 'kmd-cursor-completion.patch'


def fragments(patch, path):
    """Postimages of the pointer patch hunks, including surrounding context."""
    body = patch.split(' b/' + path + '\n', 2)[2].split('diff --git ')[0]
    return ''.join(line[1:] for line in body.splitlines(True) if line.startswith((' ', '+')))


class CursorCompletion(unittest.TestCase):
    def test_late_completion(self):
        cxx = compiler()
        if not cxx:
            self.skipTest('no C++ compiler')
        self.assertIn(FIX, (PATCHES / 'series').read_text().splitlines())
        pointer = (PATCHES / 'kmd-hardware-pointer.patch').read_text()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            adapter = root / 'viogpu/viogpu3d/viogpu_adapter.cpp'
            adapter.parent.mkdir(parents=True)
            for path in (adapter, adapter.with_suffix('.h')):
                path.write_text(fragments(pointer, str(path.relative_to(root))))
            for fixed in (False, True):
                if fixed:
                    subprocess.run(['patch', '-s', '-F0', '-p1', '-i', str(PATCHES / FIX)],
                                   cwd=root, check=True)
                code = adapter.read_text()
                callback = code.split('PAGED_CODE_SEG_END')[1].split('PAGED_CODE_SEG_BEGIN')[0]
                upload = code.split('void VioGpuAdapter::UploadCursor(void)')[1].split('\n}')[0]
                (root / 'upload.inc').write_text(
                    callback + 'void VioGpuAdapter::UploadCursor(void)' + upload + '\n}\n')
                exe = root / 'cursor'
                subprocess.run([cxx, '-std=c++17', '-Wall', '-Werror', '-I', tmp,
                                str(ROOT / 'tests/kmd/cursor_test.cpp'), '-o', str(exe)], check=True)
                result = subprocess.run([str(exe)], timeout=10)
                self.assertEqual(result.returncode, 0 if fixed else 3)
