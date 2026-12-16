#!/usr/bin/env python3
"""The kernel driver's waits for the host, checked on the build host.

Card #2561 (finding N4 of docs/reviews/win3d-driver.md). The driver source is
not in this repository, so the test takes what it needs out of
kmd-leave-waits-for-the-host.patch: the new header viogpu/common/viogpu_wait.h,
compiled with tests/kmd/wait_test.cpp against stubs of the kernel waits, and
the loop that the patch removes from EscapeResourceBusy, compiled the same way
with -DOLD_DRIVER: that one is still waiting when the program's thread is told
to end, which is the fault. The call sites are checked in the patch text.

Run from the repository root: python3 -m unittest discover -s scripts -p 'test_*.py'
"""
import subprocess
import tempfile
import unittest
from pathlib import Path

from test_kmd_create_allocation import hunks
from test_kmd_submit_bounds import compiler, header_from_patch

WIN3D = Path(__file__).resolve().parent.parent
NAME = 'kmd-leave-waits-for-the-host.patch'
PATCH = WIN3D / 'patches/kmd' / NAME
SOURCE = WIN3D / 'tests/kmd/wait_test.cpp'


def old_busy_loop(text):
    """The loop that the patch removes from EscapeResourceBusy."""
    removed, _ = hunks(text, 'viogpu/viogpu3d/viogpu_allocation.cpp')
    start = removed.index('    while (resBusy->Wait && m_busy != 0)')
    end = removed.index('    }', start)
    return '\n'.join(removed[start:end + 1]) + '\n'


class WaitPatch(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.patch = PATCH.read_text()

    def test_patch_is_in_the_series(self):
        self.assertIn(NAME, (WIN3D / 'patches/kmd/series').read_text().splitlines())

    def test_escape_waits_alertable_in_user_mode(self):
        removed, added = hunks(self.patch, 'viogpu/viogpu3d/viogpu_allocation.cpp')
        self.assertIn('        KeWaitForSingleObject(&m_busyNotification, UserRequest, KernelMode, FALSE, NULL);',
                      removed)
        body = '\n'.join(a.strip() for a in added)
        self.assertIn('status = VioGpuWaitUntilIdle(&m_busy, &m_busyNotification, UserMode);', body)
        self.assertIn('return status;', body)
        self.assertNotIn('KeWaitForSingleObject', body)

    def test_destroy_keeps_a_kernel_wait(self):
        removed, added = hunks(self.patch, 'viogpu/viogpu3d/driver.cpp')
        self.assertIn('            allocation->EscapeResourceBusy(&resBusy);', removed)
        self.assertEqual([a.strip() for a in added], ['allocation->WaitIdle();'])
        _, added = hunks(self.patch, 'viogpu/viogpu3d/viogpu_allocation.cpp')
        self.assertIn('    VioGpuWaitUntilIdle(&m_busy, &m_busyNotification, KernelMode);', added)

    def test_control_wait_gives_up_at_the_limit(self):
        removed, added = hunks(self.patch, 'viogpu/common/viogpu_queue.cpp')
        self.assertIn('            if (ctx->timeout_ms && InterlockedCompareExchange(&ctx->completion_state, 2, 0) == 0)',
                      removed)
        self.assertIn('            if (VioGpuCtrlWaitExpired(ctx->timeout_ms, timeoutCount) &&', added)
        self.assertIn('                InterlockedCompareExchange(&ctx->completion_state, 2, 0) == 0)', added)
        # The count goes up before the test, so the limit counts this timeout.
        self.assertLess(added.index('            timeoutCount++;'),
                        added.index('            if (VioGpuCtrlWaitExpired(ctx->timeout_ms, timeoutCount) &&'))


class WaitCompiled(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cxx = compiler()
        if cls.cxx is None:
            raise unittest.SkipTest('no C++ compiler on this host')
        cls.tmp = tempfile.TemporaryDirectory()
        cls.root = Path(cls.tmp.name)
        text = PATCH.read_text()
        (cls.root / 'viogpu_wait.h').write_text(header_from_patch(text, 'viogpu/common/viogpu_wait.h'))
        (cls.root / 'old_loop.inc').write_text(old_busy_loop(text))
        for name, flags in (('new', []), ('old', ['-DOLD_DRIVER'])):
            subprocess.run([cls.cxx, '-std=c++17', '-Wall', '-Werror', '-I', str(cls.root), *flags,
                            '-o', str(cls.root / name), str(SOURCE)], check=True)

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def run_case(self, exe, case=''):
        return subprocess.run([str(self.root / exe), case], capture_output=True, text=True, timeout=60)

    def test_patched_cases(self):
        for case in ('escape', 'destroy', 'idle', 'limit'):
            with self.subTest(case=case):
                r = self.run_case('new', case)
                self.assertEqual((r.returncode, r.stdout.strip()), (0, 'ok'))

    def test_the_loop_before_the_patch_does_not_leave(self):
        r = self.run_case('old')
        self.assertEqual((r.returncode, r.stdout.strip()), (3, 'still-waiting'))


if __name__ == '__main__':
    unittest.main()
