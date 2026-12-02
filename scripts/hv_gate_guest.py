"""Prepare the pinned x86_64 and aarch64 guest fixtures for the hypervisor gate.

The aarch64 boot files serve the S1 tests on the emulated aarch64 machine
(`s1_aarch64.rs`), which the gate requires like every other guest test.
"""

import fcntl
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


INPUTS = (
    "scripts/hv_gate_guest.py",
    "rust-toolchain.toml",
    "guest/build-asset.sh",
    "guest/build-agent.sh",
    "guest/cinit",
    "guest/cinit-proto",
    "guest/agent",
    "guest/agent-proto",
    "hv/justfile",
)
BOOT_FILES = ("vmlinuz", "initramfs.img", "VERSION")
ARCHES = ("x86_64", "aarch64")
GUEST_DIST = Path("guest/dist")


def cache_key():
    tracked = subprocess.check_output(["git", "ls-files", "-z", "--", *INPUTS])
    digest = hashlib.sha256()
    for name in tracked.split(b"\0")[:-1]:
        digest.update(name + b"\0")
        digest.update(hashlib.sha256(Path(os.fsdecode(name)).read_bytes()).digest())
    return digest.hexdigest()


def ready(path):
    return path.is_file() and path.stat().st_size > 0


def stage_boot_files(entry):
    for arch in ARCHES:
        dist = GUEST_DIST / arch
        dist.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=dist) as temporary:
            for name in BOOT_FILES:
                staged = Path(temporary) / name
                shutil.copyfile(entry / arch / name, staged)
                staged.replace(dist / name)


def fixtures():
    """Each fixture as (its path in the checkout, its path in a cache entry)."""
    pairs = [
        (GUEST_DIST / arch / name, Path(arch) / name)
        for arch in ARCHES
        for name in BOOT_FILES
    ]
    pairs.append((Path("hv/target/s1/rootfs.sqfs"), Path("rootfs.sqfs")))
    return pairs


def prepare(cache):
    key = cache_key()
    entry = cache / key
    cache.mkdir(parents=True, exist_ok=True)
    with (cache / f"{key}.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if all(ready(entry / cached) for _, cached in fixtures()):
            print(f"hv-gate: reusing guest fixtures {key}", file=sys.stderr, flush=True)
            stage_boot_files(entry)
            return entry / "rootfs.sqfs"

        print(f"hv-gate: building guest fixtures {key}", file=sys.stderr, flush=True)
        env = os.environ.copy()
        env.pop("CARGO_TARGET_DIR", None)
        env.update(
            VMLAB_SKIP_FIRMWARE="1",
            VMLAB_REQUIRE_ALL_TARGETS="1",
            VMLAB_AGENT_STAMP=f"agent=hv-gate-{key[:12]}",
        )
        subprocess.run(
            ["just", "guest-build", " ".join(ARCHES)],
            check=True,
            env=env,
            stdout=sys.stderr,
        )
        subprocess.run(
            ["just", "--justfile", "hv/justfile", "s1-rootfs-build"],
            check=True,
            stdout=sys.stderr,
        )

        entry.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=cache) as temporary:
            for source, cached in fixtures():
                if not ready(source):
                    raise ValueError(f"missing or empty guest fixture: {source}")
                (Path(temporary) / cached).parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(source, Path(temporary) / cached)
            for _, cached in fixtures():
                (entry / cached).parent.mkdir(parents=True, exist_ok=True)
                (Path(temporary) / cached).replace(entry / cached)
        return entry / "rootfs.sqfs"


if __name__ == "__main__":
    try:
        print(prepare(Path(sys.argv[1])).resolve())
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"hv-gate: cannot prepare required guest fixtures: {error}")
