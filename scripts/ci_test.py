#!/usr/bin/env python3
"""Run cargo test with raw libtest JSON evidence, preserving its exit status."""

import json
import os
from pathlib import Path
import shlex
import subprocess
import sys


SLOW_HV_BINARIES = {
    ("vmlab-hv-tcg", "trace_cache_bytes"),
    ("vmlab-hv-tcg-aarch64", "jit"),
    ("vmlab-hv-tcg-aarch64", "register"),
    ("vmlab-hv-tcg-rv64", "decode_sail"),
    ("vmlab-hv-tcg-rv64", "lockstep_model"),
}


def main():
    if sys.argv[1] == "--run":
        partition, binary, *args = sys.argv[2:]
        if partition != "all":
            # Cargo runs tests from their package directory and appends a hash
            # to the binary name. Include the package to distinguish both JIT suites.
            target = (Path.cwd().name, Path(binary).name.rsplit("-", 1)[0])
            is_slow = target in SLOW_HV_BINARIES
            if is_slow != (partition == "slow"):
                return 0
        os.execvpe(binary, [binary, *args, "-Z", "unstable-options",
                           "--format", "json", "--report-time"],
                   dict(os.environ, RUSTC_BOOTSTRAP="1"))
    name, *args = sys.argv[1:]
    partition = "all"
    if args[:1] == ["--hv-partition"]:
        partition, *args = args[1:]
        if partition not in {"all", "fast", "slow"}:
            raise SystemExit("expected an HV test partition: all, fast, or slow")
    harness = []
    if "--" in args:
        split = args.index("--")
        args, harness = args[:split], args[split:]
    root = Path(os.environ.get("VMLAB_TARGET_ROOT", "target"))
    if str(root) in ("", "/"):
        raise SystemExit("unsafe VMLAB_TARGET_ROOT")
    result = root.resolve() / "test-results" / f"{name}.json"
    result.parent.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ)
    # Cargo applies a target runner only to executed binaries, not rustc or
    # build scripts. Refuse an inherited runner instead of silently replacing it.
    host = subprocess.check_output(["rustc", "-vV"], text=True).split("host: ")[1].splitlines()[0]
    runner_key = "CARGO_TARGET_" + host.upper().replace("-", "_") + "_RUNNER"
    if runner_key in env or "RUSTC_BOOTSTRAP" in env:
        raise SystemExit("ci_test requires no inherited runner or RUSTC_BOOTSTRAP")
    env[runner_key] = shlex.join([
        sys.executable, str(Path(__file__).resolve()), "--run", partition,
    ])
    # Keep the runner out of rustdoc as well. Cargo otherwise passes it as
    # --test-runtool, which breaks dependency loading on the pinned toolchain.
    selected = "--lib" in args or "--bins" in args
    targets = [] if selected else ["--tests"]
    cargo_test = ["cargo", "test", "--no-fail-fast", *args]
    failures = []
    with result.open("w") as output:
        with subprocess.Popen([*cargo_test, *targets, *harness], env=env, stdout=subprocess.PIPE,
                              text=True) as process:
            for line in process.stdout:
                output.write(line)
                print(line, end="", flush=True)
                try:
                    event = json.loads(line)
                except json.JSONDecodeError:
                    continue
                if (isinstance(event, dict) and event.get("type") == "test"
                        and event.get("event") == "failed"):
                    failures.append(event["name"])
            status = process.wait()
    if partition != "slow" and "--no-run" not in args and not selected:
        with subprocess.Popen([*cargo_test, "--doc", *harness],
                              stdout=subprocess.PIPE, text=True) as process:
            for line in process.stdout:
                print(line, end="", flush=True)
                if line.startswith("test ") and line.rstrip().endswith(" ... FAILED"):
                    failures.append(line.strip().removeprefix("test ").removesuffix(" ... FAILED"))
            docs_status = process.wait()
        status = status or docs_status
    if failures:
        print(f"Failed tests ({len(failures)}) in {name}:", flush=True)
        for failure in failures:
            print(f"  {failure}", flush=True)
    print(f"Test results ({name}, exit {status}): {result}", flush=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
