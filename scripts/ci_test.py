#!/usr/bin/env python3
"""Run cargo test with raw libtest JSON evidence, preserving its exit status."""

import contextlib
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import sys
import tempfile


SLOW_HV_BINARIES = {
    ("vmlab-hv-tcg", "trace_cache_bytes"),
    ("vmlab-hv-tcg-aarch64", "jit"),
    ("vmlab-hv-tcg-aarch64", "register"),
    ("vmlab-hv-tcg-rv64", "decode_sail"),
    ("vmlab-hv-tcg-rv64", "lockstep_model"),
}

HV_BINARY_PREFIX = "ci_test hv-gate binary: "


def check_hv_revision_inputs(messages, executable):
    """Compare the VMM's actual rerun directives with the production build."""
    root = Path(__file__).resolve().parents[1]
    vmm = root / "hv/crates/vmlab-hv-vmm"
    output, = (Path(item["out_dir"]).parent / "output" for item in messages
               if item["reason"] == "build-script-executed"
               and "VMLAB_HV_GIT_REV" in dict(item["env"]))
    prefix = "cargo:rerun-if-changed="
    watched = {(vmm / line.removeprefix(prefix)).resolve()
               for line in output.read_text().splitlines() if line.startswith(prefix)}
    crates = {Path(item["manifest_path"]).parent for item in messages
              if item["reason"] == "compiler-artifact" and item["package_id"].startswith("path+")}
    required = {crate / name for crate in crates for name in ("Cargo.toml", "src")}
    # Cargo's Make dep-info includes transitive include_bytes! and include_str!
    # inputs, even when their paths were constructed by macros.
    dep_info = Path(executable).with_suffix(".d").read_text()
    _, separator, inputs = dep_info.partition(": ")
    if not separator or not inputs.strip():
        raise SystemExit("No inputs in vmlab-hv dep-info")
    # Cargo also records generated outputs and modules of the build scripts.
    generated = {Path(item["out_dir"]).resolve() for item in messages
                 if item["reason"] == "build-script-executed"}
    helpers = {root / "build/git.rs", root / "build/kvm-tests.rs"}
    for name in shlex.split(inputs):
        path = Path(name).resolve()
        if path in helpers or ".git" in path.parts or generated.intersection(path.parents):
            continue
        if not watched.intersection(path.parents):
            required.add(path)
    missing = sorted(required - watched)
    if missing:
        raise SystemExit("vmlab-hv-vmm/build.rs does not watch:\n" + "\n".join(map(str, missing)))


def build_hv_binaries(directory):
    # Ask Cargo on every run, even with a warm target directory. Both builds
    # and cargo test publish to the same path, so snapshot each result first.
    binaries = {}
    for key, features in (("VMLAB_HV_BIN", []), ("VMLAB_HV_TESTING_BIN", ["--features", "testing"])):
        artifacts = subprocess.check_output(
            ["cargo", "build", "-p", "vmlab-hv", *features, "--message-format=json-render-diagnostics"],
            text=True)
        messages = list(map(json.loads, artifacts.splitlines()))
        executable, = (item["executable"] for item in messages
                       if item.get("executable") and item["target"]["name"] == "vmlab-hv")
        if not features:
            check_hv_revision_inputs(messages, executable)
        binaries[key] = shutil.copy(executable, str(Path(directory) / key))
    return binaries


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
        if os.environ.get("VMLAB_CI_TEST_HV_SUMMARY") == "1":
            import tomllib

            # Cargo runs one test binary at a time from its package directory.
            with Path("Cargo.toml").open("rb") as manifest:
                package = tomllib.load(manifest)["package"]["name"]
            print(HV_BINARY_PREFIX + f"{package} / {Path(binary).name}", flush=True)
        # libtest otherwise drops the SKIP reason on successful tests.
        if Path(binary).name.startswith("vmlab_hv_devices-") and "--show-output" not in args:
            args.append("--show-output")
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
    hv_summary = name == "hv-gate"
    if hv_summary:
        env["VMLAB_CI_TEST_HV_SUMMARY"] = "1"
    # Keep the runner out of rustdoc as well. Cargo otherwise passes it as
    # --test-runtool, which breaks dependency loading on the pinned toolchain.
    selected = "--lib" in args or "--bins" in args
    targets = [] if selected else ["--tests"]
    cargo_test = ["cargo", "test", "--no-fail-fast", *args]
    failures = []
    counts = []
    render_skips = 0
    binary = None
    with result.open("w") as output, contextlib.ExitStack() as stack:
        if (name in ("hv", "hv-gate") and partition != "slow"
                and "--workspace" in args and "--no-run" not in args):
            directory = stack.enter_context(tempfile.TemporaryDirectory(dir=result.parent))
            env.update(build_hv_binaries(directory))
        with subprocess.Popen([*cargo_test, *targets, *harness], env=env, stdout=subprocess.PIPE,
                              text=True) as process:
            for line in process.stdout:
                if hv_summary and line.startswith(HV_BINARY_PREFIX):
                    binary = line.removeprefix(HV_BINARY_PREFIX).rstrip()
                    continue
                output.write(line)
                try:
                    event = json.loads(line)
                except json.JSONDecodeError:
                    event = None
                event_type = event.get("type") if isinstance(event, dict) else None
                # A test can try to open the device more than once.
                if (event_type == "test" and event.get("event") == "ok"
                        and "SKIP: AGX render test needs Vulkan:" in event.get("stdout", "")):
                    render_skips += 1
                if not hv_summary or event_type not in ("test", "suite"):
                    print(line, end="", flush=True)
                if event_type == "test" and event.get("event") == "failed":
                    failure = event["name"]
                    if hv_summary:
                        failure = f"{binary} / {failure}"
                        if event.get("stdout"):
                            failure += "\n" + event["stdout"].rstrip("\n")
                    failures.append(failure)
                elif hv_summary and event_type in ("test", "suite"):
                    if event.get("stdout"):
                        print(event["stdout"], end="", flush=True)
                    if event_type == "suite" and event["event"] in {"ok", "failed"}:
                        counts.append(
                            f"{binary}: {event['passed']} passed, "
                            f"{event['failed']} failed, {event['ignored']} ignored"
                        )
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
    if counts:
        print("Test binary counts:", flush=True)
        for count in counts:
            print(f"  {count}", flush=True)
    if name in ("hv", "hv-gate"):
        print(f"AGX render tests skipped without Vulkan: {render_skips}", flush=True)
    if failures:
        print(f"Failed tests ({len(failures)}) in {name}:", flush=True)
        for failure in failures:
            print(f"  {failure}", flush=True)
    print(f"Test results ({name}, exit {status}): {result}", flush=True)
    return status


if __name__ == "__main__":
    sys.exit(main())
