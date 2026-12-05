import contextlib
import io
import os
from pathlib import Path
import shlex
import tempfile
import unittest
from unittest.mock import Mock, patch

import ci_test


class EvidenceTests(unittest.TestCase):
    def test_hv_gate_summary_distinguishes_binaries_with_the_same_test_name(self):
        stream = (
            'ci_test hv-gate binary: vmlab-hv-tcg-aarch64 / jit-0123456789abcdef\n'
            '{ "type": "suite", "event": "started", "test_count": 1 }\n'
            '{ "type": "test", "event": "started", "name": "same_test" }\n'
            r'''{ "type": "test", "name": "same_test", "event": "failed", "exec_time": 0.001, "stdout": "\nthread 'same_test' panicked at tests/jit.rs:10:5:\nfirst panic\n" }''' "\n"
            '{ "type": "suite", "event": "failed", "passed": 0, "failed": 1, "ignored": 0, "measured": 0, "filtered_out": 0, "exec_time": 0.001 }\n'
            'ci_test hv-gate binary: vmlab-hv-tcg-rv64 / jit-fedcba9876543210\n'
            '{ "type": "suite", "event": "started", "test_count": 3 }\n'
            '{ "type": "test", "event": "started", "name": "same_test" }\n'
            r'''{ "type": "test", "name": "same_test", "event": "failed", "exec_time": 0.001, "stdout": "\nthread 'same_test' panicked at tests/jit.rs:20:5:\nsecond panic\n" }''' "\n"
            r'{ "type": "test", "name": "passing", "event": "ok", "exec_time": 0.001, "stdout": "guest ready\n" }' "\n"
            '{ "type": "test", "name": "skipped", "event": "ignored" }\n'
            '{ "type": "suite", "event": "failed", "passed": 1, "failed": 1, "ignored": 1, "measured": 0, "filtered_out": 0, "exec_time": 0.002 }\n'
        )
        with tempfile.TemporaryDirectory() as root, \
                patch.dict(os.environ, VMLAB_TARGET_ROOT=root), \
                patch("sys.argv", ["ci_test.py", "hv-gate", "--workspace", "--", "--show-output"]), \
                patch("subprocess.check_output", return_value="host: x86_64-unknown-linux-gnu\n"), \
                patch("subprocess.Popen") as popen, \
                contextlib.redirect_stdout(io.StringIO()) as console:
            popen.return_value.__enter__.side_effect = [
                Mock(stdout=stream.splitlines(keepends=True), wait=Mock(return_value=101)),
                Mock(stdout=["test result: ok. 0 passed; 0 failed; 0 ignored\n"],
                     wait=Mock(return_value=0)),
            ]
            self.assertEqual(ci_test.main(), 101)
            self.assertEqual(
                (Path(root) / "test-results/hv-gate.json").read_text(),
                "".join(line for line in stream.splitlines(keepends=True) if line.startswith("{")))
            self.assertIn(
                "guest ready\n"
                "test result: ok. 0 passed; 0 failed; 0 ignored\n"
                "Test binary counts:\n"
                "  vmlab-hv-tcg-aarch64 / jit-0123456789abcdef: 0 passed, 1 failed, 0 ignored\n"
                "  vmlab-hv-tcg-rv64 / jit-fedcba9876543210: 1 passed, 1 failed, 1 ignored\n"
                "Failed tests (2) in hv-gate:\n"
                "  vmlab-hv-tcg-aarch64 / jit-0123456789abcdef / same_test\n"
                "\nthread 'same_test' panicked at tests/jit.rs:10:5:\nfirst panic\n"
                "  vmlab-hv-tcg-rv64 / jit-fedcba9876543210 / same_test\n"
                "\nthread 'same_test' panicked at tests/jit.rs:20:5:\nsecond panic\n",
                console.getvalue())

    def test_raw_output_and_failure_status(self):
        for status in (0, 101):
            with self.subTest(status=status), tempfile.TemporaryDirectory() as root:
                with patch.dict(os.environ, VMLAB_TARGET_ROOT=root), \
                        patch("sys.argv", ["ci_test.py", "main", "--all-features"]), \
                        patch("subprocess.check_output", return_value="host: x86_64-unknown-linux-gnu\n"), \
                        patch("subprocess.Popen") as popen, \
                        contextlib.redirect_stdout(io.StringIO()) as console:
                    process = popen.return_value.__enter__.return_value
                    binary_output = [
                        '{"type":"test","event":"failed","name":"first_failure"}\n',
                        '{"type":"test","event":"ok","name":"later_test"}\n',
                        '{"type":"test","event":"failed","name":"last_failure"}\n',
                    ] if status else ['{"type":"suite","event":"started"}\n']
                    docs_output = [
                        "test src/lib.rs - doctest (line 1) ... FAILED\n"
                        if status else "running 0 tests\n",
                    ]
                    process.stdout = binary_output
                    process.wait.return_value = status
                    popen.return_value.__enter__.side_effect = [
                        process, Mock(stdout=docs_output, wait=Mock(return_value=1 if status else 0)),
                    ]
                    self.assertEqual(ci_test.main(), status)
                    self.assertEqual(
                        (Path(root) / "test-results/main.json").read_text(),
                        "".join(binary_output))
                    self.assertIn("main.json", console.getvalue())
                    binaries, docs = popen.call_args_list
                    self.assertIn("--all-features", binaries.args[0])
                    self.assertIn("--no-fail-fast", binaries.args[0])
                    self.assertNotIn("RUSTC_BOOTSTRAP", binaries.kwargs["env"])
                    self.assertIn("--run", binaries.kwargs["env"][
                        "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER"])
                    self.assertIn("--doc", docs.args[0])
                    self.assertIn("--no-fail-fast", docs.args[0])
                    self.assertNotIn("env", docs.kwargs)
                    if status:
                        self.assertIn(
                            "Failed tests (3) in main:\n"
                            "  first_failure\n  last_failure\n  src/lib.rs - doctest (line 1)",
                            console.getvalue())

    def test_runner_sets_bootstrap_only_for_binary(self):
        with patch("sys.argv", ["ci_test.py", "--run", "all", "/tmp/test", "arg"]), \
                patch("os.execvpe", side_effect=RuntimeError) as execute:
            with self.assertRaises(RuntimeError):
                ci_test.main()
            self.assertEqual(execute.call_args.args[:2], ("/tmp/test", [
                "/tmp/test", "arg", "-Z", "unstable-options", "--format", "json", "--report-time"]))
            self.assertEqual(execute.call_args.args[2]["RUSTC_BOOTSTRAP"], "1")

    def test_runner_partitions_hashed_jit_binaries_by_package(self):
        binary = "/tmp/target/debug/deps/jit-0123456789abcdef"
        for partition, package, should_run in (
            ("fast", "vmlab-hv-tcg-aarch64", False),
            ("slow", "vmlab-hv-tcg-aarch64", True),
            ("fast", "vmlab-hv-tcg-rv64", True),
            ("slow", "vmlab-hv-tcg-rv64", False),
        ):
            with self.subTest(partition=partition, package=package), \
                    patch.object(Path, "cwd", return_value=Path("/repo/hv/crates") / package), \
                    patch("sys.argv", ["ci_test.py", "--run", partition, binary]), \
                    patch("os.execvpe", side_effect=RuntimeError) as execute:
                if should_run:
                    with self.assertRaises(RuntimeError):
                        ci_test.main()
                    self.assertEqual(execute.call_args.args[0], binary)
                else:
                    self.assertEqual(ci_test.main(), 0)
                    execute.assert_not_called()

    def test_fast_partition_runs_doctests_and_slow_skips_them(self):
        runner_key = "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER"
        for partition in ("fast", "slow"):
            with self.subTest(partition=partition), tempfile.TemporaryDirectory() as root, \
                    patch.dict(os.environ, VMLAB_TARGET_ROOT=root), \
                    patch("sys.argv", ["ci_test.py", "hv", "--hv-partition", partition,
                                       "--workspace", "--exclude", "vmlab"]), \
                    patch("subprocess.check_output", return_value="host: x86_64-unknown-linux-gnu\n"), \
                    patch("subprocess.Popen") as popen, \
                    contextlib.redirect_stdout(io.StringIO()):
                process = popen.return_value.__enter__.return_value
                process.stdout = []
                process.wait.return_value = 0
                self.assertEqual(ci_test.main(), 0)
                runner = popen.call_args_list[0].kwargs["env"][runner_key]
                self.assertEqual(shlex.split(runner)[-2:], ["--run", partition])
                if partition == "fast":
                    self.assertEqual(popen.call_count, 2)
                    self.assertEqual(popen.call_args.args[0], [
                        "cargo", "test", "--no-fail-fast", "--workspace", "--exclude", "vmlab", "--doc"])
                else:
                    popen.assert_called_once()

    def test_selected_conformance_keeps_harness_arguments(self):
        with tempfile.TemporaryDirectory() as root, \
                patch.dict(os.environ, VMLAB_TARGET_ROOT=root), \
                patch("sys.argv", ["ci_test.py", "agent-conformance", "--lib",
                                   "external_agent", "--", "--ignored",
                                   "--nocapture", "--test-threads=1"]), \
                patch("subprocess.check_output", return_value="host: x86_64-unknown-linux-gnu\n"), \
                patch("subprocess.Popen") as popen:
            process = popen.return_value.__enter__.return_value
            process.stdout = []
            process.wait.return_value = 0
            self.assertEqual(ci_test.main(), 0)
            self.assertEqual(popen.call_args.args[0], [
                "cargo", "test", "--no-fail-fast", "--lib", "external_agent", "--", "--ignored",
                "--nocapture", "--test-threads=1"])
            popen.assert_called_once()

    def test_refuses_root(self):
        with patch.dict(os.environ, VMLAB_TARGET_ROOT="/"), \
                patch("sys.argv", ["ci_test.py", "hv"]):
            with self.assertRaises(SystemExit):
                ci_test.main()
