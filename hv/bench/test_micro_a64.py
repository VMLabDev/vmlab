import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import lib
import micro
import micro_a64
import run


class MicroA64Tests(unittest.TestCase):
    def test_backends_route_without_a_template(self):
        self.assertEqual(run.main(["--backend", "interpreter", "--arch", "aarch64",
                                   "--vcpus", "1", "--dry-run"]), 0)
        self.assertEqual(run.main(["--backend", "qemu", "--arch", "aarch64",
                                   "--guest", "flat-a64", "--vcpus", "1", "--dry-run"]), 0)
        self.assertEqual(run.main(["--backend", "jit", "--arch", "aarch64",
                                   "--vcpus", "1", "--dry-run"]), 0)
        with self.assertRaises(lib.BenchError):
            run.main(["--backend", "jit", "--arch", "x86_64", "--vcpus", "1", "--dry-run"])

    def test_riscv_interpreter_keeps_its_route(self):
        with mock.patch.object(micro_a64, "run") as a64:
            self.assertEqual(run.main(["--backend", "interpreter", "--arch", "riscv64",
                                       "--vcpus", "1", "--dry-run"]), 0)
            a64.assert_not_called()

    def test_qemu_cpu_option(self):
        # P6: another CPU model for the aarch64 QEMU rows; 3b C5 adds the
        # riscv64 VM templates (test_micro_rv64), and nowhere else.
        self.assertEqual(run.main(["--backend", "qemu", "--arch", "aarch64",
                                   "--guest", "flat-a64", "--vcpus", "1",
                                   "--qemu-cpu", "max", "--dry-run"]), 0)
        self.assertEqual(run.main(["--backend", "qemu", "--arch", "aarch64",
                                   "--guest", "flat-a64", "--vcpus", "1",
                                   "--qemu-cpu", "max,pauth=off", "--dry-run"]), 0)
        args = run.parse_args(["--qemu-cpu", "cortex-a53"])
        self.assertEqual(run.qemu_cpu(args, "aarch64"), "cortex-a53")
        self.assertEqual(run.qemu_cpu(args, "x86_64"), "max")
        self.assertEqual(run.qemu_cpu(run.parse_args([]), "aarch64"), "max")
        self.assertIn("max", micro_a64.qemu_argv("/k.elf", "max"))
        self.assertEqual(micro_a64.qemu_argv("/k.elf")[
            micro_a64.qemu_argv("/k.elf").index("-cpu") + 1], "cortex-a53")
        for argv in (["--backend", "vmlab-hv", "--arch", "aarch64"],
                     ["--backend", "qemu", "--arch", "all"],
                     ["--backend", "jit", "--arch", "aarch64", "--vcpus", "1"],
                     ["--backend", "qemu", "--arch", "riscv64", "--guest", "flat-rv64gc"],
                     ["--backend", "qemu", "--arch", "aarch64", "--qemu-cpu", "max pauth"],
                     ["--backend", "qemu", "--arch", "aarch64", "--qemu-cpu", "max,pauth"]):
            with self.subTest(argv=argv), self.assertRaises(lib.BenchError):
                run.main([*argv, *([] if "--qemu-cpu" in argv else ["--qemu-cpu", "max"]),
                          "--dry-run"])

    def test_wrong_arch_and_cpu_count_are_refused(self):
        with self.assertRaises(lib.BenchError):
            run.main(["--backend", "qemu", "--arch", "riscv64", "--guest", "flat-a64",
                      "--dry-run"])
        with self.assertRaises(lib.BenchError):
            run.main(["--backend", "interpreter", "--arch", "aarch64", "--vcpus", "4",
                      "--dry-run"])

    def test_loop_count(self):
        self.assertEqual(micro_a64.loop_expected_instructions(1), 17)
        self.assertEqual(micro_a64.loop_expected_instructions(micro_a64.LOOP_ITERATIONS),
                         300_000_014)
        for iterations in (0, 1 << 32):
            with self.assertRaises(lib.BenchError):
                micro_a64.build_loop(iterations)

    def test_images_use_no_fp_and_only_aligned_accesses(self):
        flags = micro_a64.a64_flags()
        self.assertIn("-mgeneral-regs-only", flags)
        self.assertIn("-mstrict-align", flags)

    def test_coremark_build(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            (root / "target/tcg/coremark").mkdir(parents=True)
            with mock.patch.object(lib, "REPO_DIR", root), \
                    mock.patch.object(subprocess, "check_output",
                                      side_effect=[micro.COREMARK_REVISION + "\n", ""]), \
                    mock.patch.object(subprocess, "run") as execute:
                elf, image = micro_a64.build_coremark(1000)
            self.assertEqual((elf.name, image.name), ("coremark-1000.elf", "coremark-1000.bin"))
            compiles = [call.args[0] for call in execute.call_args_list
                        if call.args[0][0] == "clang"]
            self.assertEqual(len(compiles), 6)
            self.assertTrue(all("-DITERATIONS=1000" in command for command in compiles))
        with self.assertRaises(lib.BenchError):
            micro_a64.build_coremark(0)

    def test_the_guest_verdict(self):
        good = {"exit_code": 0, "x2": 0xE714, "x3": 0x1FD7, "x4": 0x8E3A, "x5": 0}
        micro_a64.check_guest("coremark_algorithms_1000", good)
        micro_a64.check_guest("scalar_loop_300000000", {"exit_code": 0, "x2": 0})
        with self.assertRaises(lib.BenchError):
            micro_a64.check_guest("coremark_algorithms_1000", {**good, "x3": 0})
        with self.assertRaises(lib.BenchError):
            micro_a64.check_guest("scalar_loop_300000000", {"exit_code": 1})

    def test_record_holds_seconds_and_mips(self):
        rec = micro_a64.record("interpreter", "w", "c", False, "h", [3.0, 1.0, 2.0],
                               [100.0, 300.0, 150.0], {}, [])
        self.assertEqual((rec["median"], rec["spread"], rec["mips_median"]), (2.0, 2.0, 150.0))
        self.assertEqual((rec["arch"], rec["guest"], rec["unit"], rec["repeats"]),
                         ("aarch64", "flat-a64", "s", 3))


class JitReportTests(unittest.TestCase):
    def test_the_switch_and_the_last_report_of_a_run(self):
        self.assertTrue(lib.jit_enabled({"VMLAB_HV_JIT": "1"}))
        self.assertFalse(lib.jit_enabled({"VMLAB_HV_JIT": "0"}))
        self.assertTrue(lib.jit_enabled({}))
        self.assertFalse(lib.jit_enabled({"VMLAB_HV_JIT": "off"}))
        line = ('{"level":"INFO","message":"vcpu 0: JIT: {n} instructions, 7 of them in the '
                'interpreter in 2 blocks; 30 blocks compiled, 1 refused, 900 bytes of code, '
                '0 resets of the region, 3 ms of compiling"}\n')
        with tempfile.TemporaryDirectory() as run_dir:
            self.assertIsNone(lib.last_jit_report(run_dir))
            with open(Path(run_dir) / "stderr.log", "w") as log:
                log.write(line.replace("{n}", "1000"))
                log.write("other\n")
                log.write(line.replace("{n}", "2000"))
            report = lib.last_jit_report(run_dir)
        self.assertEqual(report["instructions"], 2000)
        self.assertEqual(report["interpreted_instructions"], 7)
        self.assertEqual(report["compile_ms"], 3)
        self.assertNotIn("tlb_accesses", report)
        with tempfile.TemporaryDirectory() as run_dir:
            with open(Path(run_dir) / "stderr.log", "w") as log:
                log.write(line.replace("{n}", "3000").replace(
                    'compiling"', 'compiling; fast TLB: 900 accesses, 12 misses"'))
            report = lib.last_jit_report(run_dir)
        self.assertEqual((report["tlb_accesses"], report["tlb_misses"]), (900, 12))
        self.assertNotIn("chained", report)

    def test_a_report_with_the_exits_of_chaining(self):
        line = ('{"level":"INFO","message":"vcpu 0: JIT: 1000 instructions, 7 of them in the '
                'interpreter in 2 blocks; 30 blocks compiled, 1 refused, 900 bytes of code, '
                '0 resets of the region, 3 ms of compiling; chaining: 80 chained, 15 jump cache '
                'hits, 4 unlinked, 6 jump cache misses, 12 runs entered; 9 links, 2 unlinks, '
                '5 fills, 40 clears of the jump cache"}\n')
        with tempfile.TemporaryDirectory() as run_dir:
            with open(Path(run_dir) / "stderr.log", "w") as log:
                log.write(line)
            report = lib.last_jit_report(run_dir)
        self.assertEqual((report["chained"], report["jump_hits"], report["unlinked"],
                          report["lookups"], report["entered"]), (80, 15, 4, 6, 12))
        self.assertEqual((report["links"], report["unlinks"], report["fills"], report["clears"]),
                         (9, 2, 5, 40))

    def test_a_report_with_the_flushes_of_the_fast_tlb(self):
        line = ('{"level":"INFO","message":"vcpu 0: JIT: 1000 instructions, 7 of them in the '
                'interpreter in 2 blocks; 30 blocks compiled, 1 refused, 900 bytes of code, '
                '0 resets of the region, 3 ms of compiling; fast TLB: 900 accesses, 12 misses, '
                '4 flushes, 6 scans, 2 ms flushing; machine: 40 exclusive loads, 38 exclusive '
                'stores, 5 code mails, 7 code pages, 2 ms waiting"}\n')
        with tempfile.TemporaryDirectory() as run_dir:
            with open(Path(run_dir) / "stderr.log", "w") as log:
                log.write(line)
            report = lib.last_jit_report(run_dir)
        self.assertEqual((report["tlb_accesses"], report["tlb_misses"], report["tlb_flushes"],
                          report["tlb_scans"], report["tlb_flush_ms"]), (900, 12, 4, 6, 2))
        self.assertEqual(report["exclusive_loads"], 40)

    def test_a_report_with_what_the_cpus_of_a_machine_told_each_other(self):
        line = ('{"level":"INFO","message":"vcpu 1: JIT: 1000 instructions, 7 of them in the '
                'interpreter in 2 blocks; 30 blocks compiled, 1 refused, 900 bytes of code, '
                '0 resets of the region, 3 ms of compiling; fast TLB: 900 accesses, 12 misses; '
                'machine: 40 exclusive loads, 38 exclusive stores, 5 code mails, 7 code pages, '
                '2 ms waiting"}\n')
        with tempfile.TemporaryDirectory() as run_dir:
            with open(Path(run_dir) / "stderr.log", "w") as log:
                log.write(line)
            report = lib.last_jit_report(run_dir)
        self.assertEqual((report["exclusive_loads"], report["exclusive_stores"],
                          report["code_mails"], report["code_pages"], report["wait_ms"]),
                         (40, 38, 5, 7, 2))

    def test_a_report_with_the_atomics(self):
        line = ('{"level":"INFO","message":"vcpu 1: JIT: 1000 instructions, 7 of them in the '
                'interpreter in 2 blocks; 30 blocks compiled, 1 refused, 900 bytes of code, '
                '0 resets of the region, 3 ms of compiling; fast TLB: 900 accesses, 12 misses; '
                'machine: 40 exclusive loads, 38 exclusive stores, 9 atomics, 5 code mails, '
                '7 code pages, 2 ms waiting"}\n')
        with tempfile.TemporaryDirectory() as run_dir:
            with open(Path(run_dir) / "stderr.log", "w") as log:
                log.write(line)
            report = lib.last_jit_report(run_dir)
        self.assertEqual((report["exclusive_stores"], report["atomics"], report["code_mails"]),
                         (38, 9, 5))

    def test_a_report_with_the_compiles_by_cause(self):
        line = ('{"level":"INFO","message":"vcpu 0: JIT: 1000 instructions, 7 of them in the '
                'interpreter in 2 blocks; 30 blocks compiled, 1 refused, 900 bytes of code, '
                '0 resets of the region, 3 ms of compiling; machine: 0 exclusive loads, '
                '0 exclusive stores, 0 code mails, 0 code pages, 0 ms waiting; compiles: '
                '20 first, 4 after a drop of the region, 5 after an invalidation, 2 after an '
                'eviction, 1 drops for the memory; translations: 28 blocks, 6 ms"}\n')
        with tempfile.TemporaryDirectory() as run_dir:
            with open(Path(run_dir) / "stderr.log", "w") as log:
                log.write(line)
            report = lib.last_jit_report(run_dir)
        self.assertEqual((report["compiles_first"], report["compiles_region"],
                          report["compiles_invalidated"], report["compiles_evicted"],
                          report["memory_resets"], report["translations"],
                          report["translation_ms"]), (20, 4, 5, 2, 1, 28, 6))

    def test_a_report_with_the_returns_to_the_loop_by_reason(self):
        line = ('{"level":"INFO","message":"vcpu 0: JIT: 1000 instructions, 7 of them in the '
                'interpreter in 2 blocks; 30 blocks compiled, 1 refused, 900 bytes of code, '
                '0 resets of the region, 3 ms of compiling; fast TLB: 900 accesses, 12 misses; '
                'machine: 40 exclusive loads, 38 exclusive stores, 5 code mails, 7 code pages, '
                '2 ms waiting; compiles: 20 first, 4 after a drop of the region, 5 after an '
                'invalidation, 2 after an eviction, 1 drops for the memory; translations: 28 '
                'blocks, 6 ms; returns: 50 jump cache misses served in code, 11 at a block '
                'that the loop ends, 3 with nothing to chain to, 9 at the budget, 2 kicked; '
                '17 changes of the address space kept the jump cache"}\n')
        with tempfile.TemporaryDirectory() as run_dir:
            with open(Path(run_dir) / "stderr.log", "w") as log:
                log.write(line)
            report = lib.last_jit_report(run_dir)
        self.assertEqual((report["jump_served"], report["returns_terminal"],
                          report["returns_done"], report["returns_budget"],
                          report["returns_kicked"], report["jump_spaces"]),
                         (50, 11, 3, 9, 2, 17))
        self.assertEqual((report["wait_ms"], report["translation_ms"]), (2, 6))

    def test_a_report_with_why_the_links_were_unlinked(self):
        line = ('{"level":"INFO","message":"vcpu 1: JIT: 1000 instructions, 7 of them in the '
                'interpreter in 2 blocks; 30 blocks compiled, 1 refused, 900 bytes of code, '
                '0 resets of the region, 3 ms of compiling; superblocks: 4 joins, 2 side exits; '
                'terminals: 60 served in code, 8 served then left; epochs: 12 after a store '
                'into code, 345 after another write, 6 unlinks for dropped blocks, 78 '
                'terminals left to an epoch; code: 90 links cut for writes into it, 21 pages '
                'ended, 44 blocks ended, 3 whole epochs, 5 blocks run once; by kind, returned/served: eret 1/2"}\n')
        with tempfile.TemporaryDirectory() as run_dir:
            with open(Path(run_dir) / "stderr.log", "w") as log:
                log.write(line)
            report = lib.last_jit_report(run_dir)
        self.assertEqual((report["returns_trapped"], report["epochs_written"],
                          report["epochs_moved"], report["unlinks_dropped"],
                          report["terminal_epoch"]), (8, 12, 345, 6, 78))
        self.assertEqual((report["code_unlinks"], report["pages_ended"],
                          report["blocks_ended"], report["epochs_whole"],
                          report["unpublished"]), (90, 21, 44, 3, 5))


if __name__ == "__main__":
    unittest.main()
