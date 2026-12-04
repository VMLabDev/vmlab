import contextlib
import io
import os
from pathlib import Path
import shlex
import tempfile
import unittest
from unittest.mock import patch

import ci_test


class EvidenceTests(unittest.TestCase):
    def test_raw_output_and_failure_status(self):
        for status in (0, 101):
            with self.subTest(status=status), tempfile.TemporaryDirectory() as root:
                with patch.dict(os.environ, VMLAB_TARGET_ROOT=root), \
                        patch("sys.argv", ["ci_test.py", "main", "--all-features"]), \
                        patch("subprocess.check_output", return_value="host: x86_64-unknown-linux-gnu\n"), \
                        patch("subprocess.run") as docs, \
                        patch("subprocess.Popen") as popen, \
                        contextlib.redirect_stdout(io.StringIO()) as console:
                    process = popen.return_value.__enter__.return_value
                    process.stdout = ['{"type":"suite","event":"started"}\n']
                    process.wait.return_value = status
                    docs.return_value.returncode = 0
                    self.assertEqual(ci_test.main(), status)
                    self.assertEqual(
                        (Path(root) / "test-results/main.json").read_text(),
                        '{"type":"suite","event":"started"}\n')
                    self.assertIn("main.json", console.getvalue())
                    self.assertIn("--all-features", popen.call_args.args[0])
                    self.assertNotIn("RUSTC_BOOTSTRAP", popen.call_args.kwargs["env"])
                    self.assertIn("--run", popen.call_args.kwargs["env"][
                        "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER"])
                    if status == 0:
                        self.assertIn("--doc", docs.call_args.args[0])
                        self.assertNotIn("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER",
                                         docs.call_args.kwargs["env"])
                    else:
                        docs.assert_not_called()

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
                    patch("subprocess.run") as docs, \
                    patch("subprocess.Popen") as popen, \
                    contextlib.redirect_stdout(io.StringIO()):
                process = popen.return_value.__enter__.return_value
                process.stdout = []
                process.wait.return_value = 0
                docs.return_value.returncode = 0
                self.assertEqual(ci_test.main(), 0)
                runner = popen.call_args.kwargs["env"][runner_key]
                self.assertEqual(shlex.split(runner)[-2:], ["--run", partition])
                if partition == "fast":
                    docs.assert_called_once()
                    self.assertEqual(docs.call_args.args[0], [
                        "cargo", "test", "--workspace", "--exclude", "vmlab", "--doc"])
                else:
                    docs.assert_not_called()

    def test_selected_conformance_keeps_harness_arguments(self):
        with tempfile.TemporaryDirectory() as root, \
                patch.dict(os.environ, VMLAB_TARGET_ROOT=root), \
                patch("sys.argv", ["ci_test.py", "agent-conformance", "--lib",
                                   "external_agent", "--", "--ignored",
                                   "--nocapture", "--test-threads=1"]), \
                patch("subprocess.check_output", return_value="host: x86_64-unknown-linux-gnu\n"), \
                patch("subprocess.run") as docs, \
                patch("subprocess.Popen") as popen:
            process = popen.return_value.__enter__.return_value
            process.stdout = []
            process.wait.return_value = 0
            self.assertEqual(ci_test.main(), 0)
            self.assertEqual(popen.call_args.args[0], [
                "cargo", "test", "--lib", "external_agent", "--", "--ignored",
                "--nocapture", "--test-threads=1"])
            docs.assert_not_called()

    def test_refuses_root(self):
        with patch.dict(os.environ, VMLAB_TARGET_ROOT="/"), \
                patch("sys.argv", ["ci_test.py", "hv"]):
            with self.assertRaises(SystemExit):
                ci_test.main()
