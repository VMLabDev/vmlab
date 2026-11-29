"""The flat rv64gc images on the run loop of the new core (3b card C5).

The backend `interpreter-block` runs the images of `bench/rv64` that the 3a
backends and QEMU's flat rows run (`micro.py`) on `vmlab-hv-tcg-rv64`, the
interpreter of the block form (3b DESIGN.md E3b, G8f), example `rv64_flat`.
The backend `jit` runs them on the same loop with its JIT forms (card C8,
G8), which `VMLAB_HV_JIT` turns on and off.
Two workloads, under the same keys as the QEMU rows of guest `flat-rv64gc`,
so that `bench-report` sets them side by side:

- the scalar loop of `bench/rv64/loop.S`, 10,000,000 iterations. Its count
  is known ahead (micro.loop_expected_instructions) and is the budget of the
  run: the image spins on itself after its HTIF exit store.
- CoreMark's algorithm mix of `bench/rv64/coremark.c`, 1,000 iterations.
  The image returns non-zero unless CoreMark's own checksums (list, matrix,
  state) are the ones of a performance run and its error count is zero, and
  stores that verdict as its HTIF exit code, then stops at an `ecall`.

A run that does not end with exit code 0 fails. The time is that of the run
inside the process, with the translation of the blocks in it: nothing is
warmed first. The pin is the bench's reserved whole core (lib.reserve_cores,
card #1205), with the host load of each repeat in `env`."""
import datetime
import os
import statistics

import lib
import micro

BACKEND = "interpreter-block"
BACKENDS = ("interpreter-block", "jit")
GUEST = "flat-rv64gc"
LOOP_ITERATIONS = micro.LOOP_ITERATIONS
COREMARK_ITERATIONS = 1000
COREMARK_LIMIT = 1_000_000_000
WORKLOADS = (f"scalar_loop_{3 * LOOP_ITERATIONS}_warm",
             f"coremark_algorithms_{COREMARK_ITERATIONS}_warm")
BACKEND_VERSIONS = {
    "interpreter-block": "vmlab-hv-tcg-rv64 block-form interpreter (card C2/C3 loop)",
    "jit": "vmlab-hv-tcg-rv64 JIT forms over the x86-64 emitter (card C8)"}
BACKEND_VERSION = BACKEND_VERSIONS[BACKEND]


def core_binary():
    return micro.example_binary("vmlab-hv-tcg-rv64", "rv64_flat")


def build_workloads():
    """name -> (image, budget, the count that is known ahead or None)."""
    _, loop_image = micro.build_loop(LOOP_ITERATIONS)
    expected = micro.loop_expected_instructions(LOOP_ITERATIONS)
    coremark_image = micro.build_coremark(COREMARK_ITERATIONS)
    return {WORKLOADS[0]: (loop_image, expected, expected),
            WORKLOADS[1]: (coremark_image, COREMARK_LIMIT, None)}


def check_guest(name, result, expected):
    """The guest's own verdict, the way it stopped and the known count."""
    if result.get("exit_code") != 0:
        raise lib.BenchError(f"{name}: the guest failed: {result}")
    want = "budget" if expected is not None else "ecall"
    if result.get("stop") != want:
        raise lib.BenchError(f"{name}: stopped at {result.get('stop')}, not {want}: {result}")
    if expected is not None and result["instructions"] != expected:
        raise lib.BenchError(f"{name}: count {result['instructions']} != {expected}")


def record(name, commit, dirty, host, samples, mips, noise, raw, backend=BACKEND):
    return {"recorded": datetime.datetime.now().isoformat(timespec="seconds"),
            "commit": commit, "dirty": dirty, "host": host, "backend": backend,
            "arch": "riscv64", "guest": GUEST, "vcpus": 1, "workload": name,
            "unit": "s", "direction": "lower", "repeats": len(samples), "samples": samples,
            "median": statistics.median(samples), "spread": max(samples) - min(samples),
            "mips_samples": mips, "mips_median": statistics.median(mips),
            "qemu_baseline": None, "env": noise, "measurements": raw}


def run(args, commit, dirty, host, log):
    if args.arch not in ("all", "riscv64"):
        raise lib.BenchError("the guest flat-rv64gc is a riscv64 image")
    if (args.vcpus or "1") != "1":
        raise lib.BenchError("the flat rv64gc images run on one hart: --vcpus 1")
    if args.repeats < 1:
        raise lib.BenchError("repeats must be positive")
    backend = getattr(args, "backend", BACKEND)
    if backend not in BACKENDS:
        raise lib.BenchError(f"the flat rv64gc images run on {BACKENDS}, not {backend}")
    pin, cores = lib.reserve_cores(1, args.cpus)
    log(f"flat rv64gc micro-benchmarks: {backend}, pin={pin} chosen={cores['chosen']}")
    if args.dry_run:
        return 0
    binary = core_binary()
    environment = dict(os.environ)
    environment["VMLAB_HV_JIT"] = "1" if backend == "jit" else "0"
    reserved = lib.parse_cpu_list(pin)
    for name, (image, budget, expected) in build_workloads().items():
        noise = {"governor": lib.read_governor(), "loadavg_start": lib.read_loadavg(),
                 "pin": pin, "cores": cores, "memory_max": lib.MEMORY_MAX,
                 "host_cpus": os.cpu_count(), "coremark_revision": micro.COREMARK_REVISION,
                 "backend_version": BACKEND_VERSIONS[backend], "warmup_excluded": False,
                 "repeat_host_load": []}
        samples, mips, raw = [], [], []
        for repeat in range(args.repeats):
            before = lib.read_cpu_times()
            result = micro.measure([*lib.systemd_run_prefix(), *lib.taskset_prefix(pin),
                                    binary, str(image), str(budget)], environment)
            noise["repeat_host_load"].append(lib.host_load(before, lib.read_cpu_times(),
                                                           reserved))
            check_guest(name, result, expected)
            raw.append(result)
            samples.append(result["seconds"])
            mips.append(result["mips"])
            log(f"{name} repeat {repeat + 1}: {result['mips']:.2f} MIPS,"
                f" {result['instructions']} instructions")
        if len({r["instructions"] for r in raw}) != 1:
            raise lib.BenchError(f"nondeterministic instruction count: {name}")
        noise["instruction_count"] = raw[0]["instructions"]
        noise["jit"] = bool(raw[0].get("jit"))
        noise["loadavg_end"] = lib.read_loadavg()
        rec = record(name, commit, dirty, host, samples, mips, noise, raw, backend)
        rec["qemu_baseline"] = lib.latest_baseline(lib.read_history("riscv64"), "riscv64",
                                                   GUEST, 1, name)
        lib.append_history("riscv64", rec)
    return 0
