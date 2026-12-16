#!/usr/bin/env python3
"""A DMA packet that cannot be allocated or queued, checked on the build host.

Card #2561 (finding N5 of docs/reviews/win3d-driver.md). Before
kmd-fail-dma-without-bugcheck.patch the kernel driver bugchecked (0xE2) when
the pool had no memory for the copy of a submit and when a packet of a DMA
buffer or a scanout request could not be queued. The driver source is not in
this repository, so the test checks in the patch that every one of those
bugchecks goes, and compiles VioGpuCommand::FailPacket, which takes their
place, out of the patch with tests/kmd/fail_packet_test.cpp.

Run from the repository root: python3 -m unittest discover -s scripts -p 'test_*.py'
"""
import subprocess
import tempfile
import unittest
from pathlib import Path

from test_kmd_create_allocation import hunks
from test_kmd_submit_bounds import compiler

WIN3D = Path(__file__).resolve().parent.parent
NAME = 'kmd-fail-dma-without-bugcheck.patch'
PATCH = WIN3D / 'patches/kmd' / NAME
SOURCE = WIN3D / 'tests/kmd/fail_packet_test.cpp'
COMMAND = 'viogpu/viogpu3d/viogpu_command.cpp'
QUEUE = 'viogpu/common/viogpu_queue.cpp'


def fail_packet(text):
    """VioGpuCommand::FailPacket as the patch adds it."""
    _, added = hunks(text, COMMAND)
    start = added.index('void VioGpuCommand::FailPacket(UINT packetType, UINT ret)')
    end = added.index('}', start)
    return '\n'.join(added[start:end + 1]) + '\n'


class DmaFailurePatch(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.patch = PATCH.read_text()

    def test_patch_is_in_the_series(self):
        self.assertIn(NAME, (WIN3D / 'patches/kmd/series').read_text().splitlines())

    def test_run_has_no_bugcheck_left(self):
        removed, added = hunks(self.patch, COMMAND)
        self.assertIn("                                         static_cast<ULONG_PTR>('OIVg'),", removed)
        self.assertEqual(sum(r.strip() == 'BugCheckDmaQueueSubmitFailure(this,' for r in removed), 6)
        self.assertIn('__declspec(noreturn) static void BugCheckDmaQueueSubmitFailure(PVOID command,', removed)
        self.assertFalse([a for a in added if 'BugCheck' in a])
        calls = [a.strip() for a in added if a.strip().startswith('FailPacket(')]
        self.assertEqual(len(calls), 7, calls)

    def test_a_submit_without_memory_fails_its_packet(self):
        _, added = hunks(self.patch, COMMAND)
        body = [a.strip() for a in added]
        at = body.index('FailPacket(cmdHdr->type, static_cast<UINT>(STATUS_INSUFFICIENT_RESOURCES));')
        self.assertEqual(body[at + 1], 'break;')
        self.assertIn('("%s fence_id=%u no memory for the submit buffer (size=%u)\\n",', body[at - 5:at])

    def test_a_rejected_scanout_request_is_released(self):
        removed, added = hunks(self.patch, QUEUE)
        self.assertEqual(removed.count('        BugCheckCtrlQueueSubmitFailure(vbuf, ret);'), 2)
        self.assertEqual(added.count('        ReleaseBuffer(vbuf);'), 2)
        self.assertFalse([a for a in added if 'BugCheck' in a])

    def test_a_buffer_without_memory_is_null_not_a_write_to_null(self):
        removed, added = hunks(self.patch, QUEUE)
        self.assertIn('    ASSERT(pbuf);', removed)
        self.assertLess(added.index('    if (!pbuf)'), added.index('        return NULL;'))
        # SubmitNop tests the buffer before it writes the command.
        self.assertIn('    if (!cmd || !vbuf)', added)


class FailPacketCompiled(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.cxx = compiler()
        if cls.cxx is None:
            raise unittest.SkipTest('no C++ compiler on this host')
        cls.tmp = tempfile.TemporaryDirectory()
        cls.root = Path(cls.tmp.name)
        (cls.root / 'fail_packet.inc').write_text(fail_packet(PATCH.read_text()))
        cls.exe = cls.root / 'fail_packet'
        subprocess.run([cls.cxx, '-std=c++17', '-Wall', '-Werror', '-I', str(cls.root),
                        '-o', str(cls.exe), str(SOURCE)], check=True)

    @classmethod
    def tearDownClass(cls):
        cls.tmp.cleanup()

    def test_fail_packet(self):
        for case in ('', 'nop-fails'):
            with self.subTest(case=case):
                r = subprocess.run([str(self.exe), case], capture_output=True, text=True, timeout=60)
                self.assertEqual((r.returncode, r.stdout.strip()), (0, 'ok'), r.stdout)


if __name__ == '__main__':
    unittest.main()
