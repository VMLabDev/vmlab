import contextlib
import io
import json
import os
from pathlib import Path
import shlex
import tempfile
import unittest
from unittest.mock import Mock, patch

import ci_test


class EvidenceTests(unittest.TestCase):
    def test_hv_gate_summary_distinguishes_binaries_with_the_same_test_name(self):
        # Recorded from two rustc --test binaries on helios, with runner markers.
        stream = r"""ci_test hv-gate binary: fixture-first / jit-first
{ "type": "suite", "event": "started", "test_count": 3 }
{ "type": "test", "event": "started", "name": "passing" }
{ "type": "test", "name": "passing", "event": "ok", "exec_time": 0.000001112, "stdout": "guest ready\n" }
{ "type": "test", "event": "started", "name": "same_test" }
{ "type": "test", "name": "same_test", "event": "failed", "exec_time": 0.000023193, "stdout": "\nthread 'same_test' (3477868) panicked at <anon>:1:26:\nfirst panic\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n" }
{ "type": "test", "event": "started", "name": "skipped" }
{ "type": "test", "name": "skipped", "event": "ignored" }
{ "type": "suite", "event": "failed", "passed": 1, "failed": 1, "ignored": 1, "measured": 0, "filtered_out": 0, "exec_time": 0.00013262 }
ci_test hv-gate binary: fixture-second / jit-second
{ "type": "suite", "event": "started", "test_count": 3 }
{ "type": "test", "event": "started", "name": "passing" }
{ "type": "test", "name": "passing", "event": "ok", "exec_time": 0.000000621, "stdout": "guest ready\n" }
{ "type": "test", "event": "started", "name": "same_test" }
{ "type": "test", "name": "same_test", "event": "failed", "exec_time": 0.000014788, "stdout": "\nthread 'same_test' (3477906) panicked at <anon>:1:26:\nsecond panic\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n" }
{ "type": "test", "event": "started", "name": "skipped" }
{ "type": "test", "name": "skipped", "event": "ignored" }
{ "type": "suite", "event": "failed", "passed": 1, "failed": 1, "ignored": 1, "measured": 0, "filtered_out": 0, "exec_time": 0.000123342 }
"""
        with tempfile.TemporaryDirectory() as root, \
                patch.dict(os.environ, VMLAB_TARGET_ROOT=root), \
                patch("sys.argv", ["ci_test.py", "hv-gate", "--workspace", "--", "--show-output"]), \
                patch.object(ci_test, "build_hv_binaries", return_value={}), \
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
                "guest ready\nguest ready\n"
                "test result: ok. 0 passed; 0 failed; 0 ignored\n"
                "Test binary counts:\n"
                "  fixture-first / jit-first: 1 passed, 1 failed, 1 ignored\n"
                "  fixture-second / jit-second: 1 passed, 1 failed, 1 ignored\n"
                "AGX render tests skipped without Vulkan: 0\n"
                "Failed tests (2) in hv-gate:\n"
                "  fixture-first / jit-first / same_test\n"
                "\nthread 'same_test' (3477868) panicked at <anon>:1:26:\nfirst panic\n"
                "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n"
                "  fixture-second / jit-second / same_test\n"
                "\nthread 'same_test' (3477906) panicked at <anon>:1:26:\nsecond panic\n"
                "note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n",
                console.getvalue())

    def test_render_skips_count_tests_once_and_keep_raw_evidence(self):
        binary = "/tmp/vmlab_hv_devices-123"
        with patch("sys.argv", ["ci_test.py", "--run", "fast", binary]), \
                patch("os.execvpe", side_effect=RuntimeError) as execute:
            with self.assertRaises(RuntimeError):
                ci_test.main()
            self.assertIn("--show-output", execute.call_args.args[1])

        stream = r"""{"type":"test","name":"a","event":"ok","stdout":"SKIP: AGX render test needs Vulkan: missing\nSKIP: AGX render test needs Vulkan: missing\n"}
{"type":"test","name":"b","event":"ok","stdout":"SKIP: no KVM\n"}
{"type":"test","name":"c","event":"ok","stdout":"agx render test on GPU\n"}
"""
        with tempfile.TemporaryDirectory() as root, \
                patch.dict(os.environ, VMLAB_TARGET_ROOT=root), \
                patch("sys.argv", ["ci_test.py", "hv", "--lib"]), \
                patch("subprocess.check_output", return_value="host: x86_64-unknown-linux-gnu\n"), \
                patch("subprocess.Popen") as popen, \
                contextlib.redirect_stdout(io.StringIO()) as console:
            process = popen.return_value.__enter__.return_value
            process.stdout = stream.splitlines(keepends=True)
            process.wait.return_value = 0
            self.assertEqual(ci_test.main(), 0)
            self.assertIn("AGX render tests skipped without Vulkan: 1\n", console.getvalue())
            self.assertEqual((Path(root) / "test-results/hv.json").read_text(), stream)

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

    def test_hv_revision_inputs_cover_production_files_and_local_crates(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            executable = root / "vmlab-hv"
            messages = [
                {"reason": "build-script-executed", "out_dir": str(root / "out"),
                 "env": [["VMLAB_HV_GIT_REV", "revision"]]},
                {"reason": "compiler-artifact", "package_id": "path+file:///local",
                 "manifest_path": str(root / "local/Cargo.toml")},
            ]
            executable.with_suffix(".d").write_text(
                f"{executable}: {root}/local/src/nested/data {root}/out/generated.rs "
                f"{root}/tests/outside.txt {root}/hwref/DSDT\n")
            watches = ["local/src", "local/Cargo.toml", "tests/outside.txt", "hwref/DSDT"]
            for omitted in [None, *watches]:
                with self.subTest(omitted=omitted):
                    (root / "output").write_text("".join(
                        f"cargo:rerun-if-changed={root / name}\n"
                        for name in watches if name != omitted))
                    if omitted is None:
                        ci_test.check_hv_revision_inputs(messages, executable)
                    else:
                        with self.assertRaises(SystemExit) as error:
                            ci_test.check_hv_revision_inputs(messages, executable)
                        self.assertIn(str(root / omitted), str(error.exception).splitlines())

    @patch.object(ci_test, "check_hv_revision_inputs")
    def test_workspace_shared_builds_and_doctests_by_name_and_partition(self, check_inputs):
        runner_key = "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER"

        def build(command, text):
            if command == ["rustc", "-vV"]:
                return "host: x86_64-unknown-linux-gnu\n"
            self.assertEqual(command[:4], ["cargo", "build", "-p", "vmlab-hv"])
            # Cargo overwrites the same file on each build.
            executable = Path(root) / "vmlab-hv"
            executable.write_text("testing" if "--features" in command else "plain")
            return json.dumps({"target": {"name": "vmlab-hv"}, "executable": str(executable)})

        def run(command, **kwargs):
            env = kwargs.get("env", {})
            if prebuild and "--doc" not in command:
                self.assertEqual(Path(env["VMLAB_HV_BIN"]).read_text(), "plain")
                self.assertEqual(Path(env["VMLAB_HV_TESTING_BIN"]).read_text(), "testing")
            return popen.return_value

        for name, partition, prebuild in (
            ("hv", "fast", True),
            ("hv", "slow", False),
            ("hv-gate", "all", True),
            ("main", "all", False),
        ):
            check_inputs.reset_mock()
            options = [] if partition == "all" else ["--hv-partition", partition]
            with self.subTest(name=name, partition=partition), tempfile.TemporaryDirectory() as root, \
                    patch.dict(os.environ, VMLAB_TARGET_ROOT=root), \
                    patch("sys.argv", ["ci_test.py", name, *options,
                                       "--workspace", "--exclude", "vmlab"]), \
                    patch("subprocess.check_output", side_effect=build) as commands, \
                    patch("subprocess.Popen", side_effect=run) as popen, \
                    contextlib.redirect_stdout(io.StringIO()):
                process = popen.return_value.__enter__.return_value
                process.stdout = []
                process.wait.return_value = 0
                self.assertEqual(ci_test.main(), 0)
                self.assertEqual(commands.call_count, 3 if prebuild else 1)
                self.assertEqual(check_inputs.call_count, 1 if prebuild else 0)
                runner = popen.call_args_list[0].kwargs["env"][runner_key]
                self.assertEqual(shlex.split(runner)[-2:], ["--run", partition])
                if partition != "slow":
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
