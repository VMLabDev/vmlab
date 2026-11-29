import argparse
import tempfile
import unittest
from unittest import mock

import lib
import micro
import micro_rv64
import run


@mock.patch.object(lib, "reserve_cores", return_value=("15,31", {"chosen": "free"}))
class FlatCoreTests(unittest.TestCase):
    def test_routes_without_template_lookup(self, _):
        self.assertEqual(run.main(["--backend", "interpreter-block", "--arch", "riscv64",
                                   "--vcpus", "1", "--dry-run"]), 0)

    def test_the_jit_backend_takes_the_same_route(self, _):
        self.assertEqual(run.main(["--backend", "jit", "--arch", "riscv64",
                                   "--vcpus", "1", "--dry-run"]), 0)

    def test_refuses_another_arch_more_harts_and_a_cpu_model(self, _):
        for argv in (["--arch", "aarch64"], ["--arch", "riscv64", "--vcpus", "2"],
                     ["--arch", "riscv64", "--qemu-cpu", "max"],
                     ["--arch", "riscv64", "--suite", "boot"]):
            with self.assertRaises(lib.BenchError):
                run.main(["--backend", "interpreter-block", "--dry-run", *argv])

    def test_workloads_share_the_keys_of_the_qemu_rows(self, _):
        self.assertEqual(micro_rv64.WORKLOADS,
                         ("scalar_loop_30000000_warm", "coremark_algorithms_1000_warm"))

    def test_the_guest_verdict_and_the_known_count(self, _):
        count = micro.loop_expected_instructions(micro.LOOP_ITERATIONS)
        loop = {"exit_code": 0, "stop": "budget", "instructions": count}
        micro_rv64.check_guest("scalar_loop", loop, count)
        for bad in ({**loop, "exit_code": 1}, {**loop, "stop": "ecall"},
                    {**loop, "instructions": count + 1}):
            with self.assertRaises(lib.BenchError):
                micro_rv64.check_guest("scalar_loop", bad, count)
        coremark = {"exit_code": 0, "stop": "ecall", "instructions": 304258501}
        micro_rv64.check_guest("coremark", coremark, None)
        # A wrong CoreMark checksum makes the image exit with 1.
        with self.assertRaises(lib.BenchError):
            micro_rv64.check_guest("coremark", {**coremark, "exit_code": 1}, None)

    def test_a_row_carries_mips_and_the_qemu_baseline(self, _):
        with tempfile.TemporaryDirectory() as temporary, \
                mock.patch.object(lib, "HISTORY_DIR", temporary):
            lib.append_history("riscv64", {
                "recorded": "t0", "commit": "c", "backend": "qemu", "arch": "riscv64",
                "guest": "flat-rv64gc", "vcpus": 1, "workload": micro_rv64.WORKLOADS[1],
                "median": 0.078, "spread": 0.01, "env": {"qemu": {"cpu": "rv64"}}})
            results = iter([{"instructions": 300, "seconds": s, "mips": 300 / s / 1e6,
                             "exit_code": 0, "stop": "ecall"} for s in (2.0, 1.0, 3.0)])
            workloads = {micro_rv64.WORKLOADS[1]: ("image.bin", 1000, None)}
            args = argparse.Namespace(arch="riscv64", vcpus="1", repeats=3, cpus=None,
                                      dry_run=False)
            with mock.patch.object(micro_rv64, "core_binary", return_value="rv64_flat"), \
                    mock.patch.object(micro_rv64, "build_workloads", return_value=workloads), \
                    mock.patch.object(micro, "measure", side_effect=lambda *a, **k: next(results)):
                self.assertEqual(micro_rv64.run(args, "c" * 40, False, "h", lambda m: None), 0)
            row = lib.read_history("riscv64")[-1]
        self.assertEqual(row["backend"], "interpreter-block")
        self.assertEqual(row["median"], 2.0)
        self.assertEqual(row["mips_samples"], [150e-6, 300e-6, 100e-6])
        self.assertEqual(row["qemu_baseline"]["median"], 0.078)
        self.assertEqual(len(row["env"]["repeat_host_load"]), 3)
        self.assertEqual(row["env"]["pin"], "15,31")


class QemuCpuTests(unittest.TestCase):
    def test_a_riscv64_template_takes_a_cpu_model(self):
        args = run.parse_args(["--backend", "qemu", "--arch", "riscv64",
                               "--qemu-cpu", "rv64,h=off,sv57=off"])
        run.check_qemu_cpu(args, ["riscv64"])
        self.assertEqual(run.qemu_cpu(args, "riscv64"), "rv64,h=off,sv57=off")
        self.assertEqual(run.qemu_cpu(run.parse_args([]), "riscv64"), "max")

    def test_not_for_the_flat_images_or_two_arches(self):
        for argv, arches in ((["--guest", "flat-rv64gc"], ["riscv64"]), ([], ["aarch64", "riscv64"])):
            args = run.parse_args(["--backend", "qemu", "--qemu-cpu", "max", *argv])
            with self.assertRaises(lib.BenchError):
                run.check_qemu_cpu(args, arches)


if __name__ == "__main__":
    unittest.main()
