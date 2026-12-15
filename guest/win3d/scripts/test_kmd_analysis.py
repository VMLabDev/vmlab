"""Run the start of the KMD build with two small VirtioLib inputs."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


BUILD = Path(__file__).resolve().parents[1] / 'build/kmd'


class KernelAnalysis(unittest.TestCase):
    def test_reports_bounds_and_stops_on_analyzer_failure(self):
        clang = shutil.which('clang')
        if not clang:
            self.skipTest('needs clang with the static analyzer')
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / 'bin').mkdir()
            (root / 'bin/clang').symlink_to(clang)
            kit = root / 'c/Include/10.0.26100.0'
            for directory in ('km/crt', 'shared', 'um'):
                (kit / directory).mkdir(parents=True)
            (kit / 'shared/warning.h').touch()
            lib = root / 'src/VirtIO'
            lib.mkdir(parents=True)
            (lib / 'intrin.h').touch()
            (lib / 'VirtIOPCICommon.c').write_text("""
                int read_slot(int i) {
                    int slots[3] = {0};
                    if (i == 4) return slots[i];
                    return 0;
                }
            """)
            (lib / 'VirtIOPCILegacy.c').write_text("""
                #ifdef __clang_analyzer__
                #error analyzer failure sentinel
                #endif
            """)
            result = subprocess.run(
                ['bash', BUILD / 'compile-kmd.sh'], cwd=root,
                env=dict(os.environ, TOOLCHAIN=root, SDK=root, WDK=root,
                         SRC=root / 'src', OBJ=root / 'obj', OUT=root / 'out',
                         DRIVER_VERSION='1.2.3.4'),
                capture_output=True, text=True)
            self.assertIn('[security.ArrayBound]', result.stderr)
            self.assertIn('analyzer failure sentinel', result.stderr)
            self.assertNotEqual(result.returncode, 0)
            self.assertNotIn('VirtIOPCIModern.c', result.stdout)
