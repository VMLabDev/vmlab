#!/usr/bin/env python3
"""Run deqp-vk case lists on Mesa's asahi drm-shim, a group at a time (GZ21).

    shimrun.py <deqp-vk> <mustpass-dir> <out-dir> <jobs> <group>=<prefix>[,<prefix>...] ...

The cases of a group are the lines of the must-pass lists under
<mustpass-dir> that start with one of its prefixes. They run in pieces of
at most 500 cases, <jobs> at a time, each piece's standard output in
<out-dir>/<group>/<piece>-<attempt>.out, a line at a time (stdbuf), so that
the output of a run that stops says which case it was in. The drm-shim executes nothing, so a
case can stop the program or wait for ever: when deqp-vk ends without the
result of the case it started last, or prints nothing for 120 seconds, that
case is recorded as Crash or Timeout and the piece goes on with the cases
that have not started. deqp-vk itself ends a run after a case that lost
the device (DeviceLost): the piece goes on in the same way.
<out-dir>/<group>.results has one `<case> <status>` line for each case.
The program may be another dEQP module (GZ30c runs deqp-gles2): the lists
are read for every name that starts with `dEQP-`, and DEQP_ARGS adds its
words to each run.
"""

import concurrent.futures
import os
import re
import resource
import shutil
import subprocess
import sys
import time

CASE = re.compile(r"^Test case '([^']+)'\.\.")
STATUS = re.compile(
    r"^  (Pass|Fail|NotSupported|QualityWarning|CompatibilityWarning|InternalError|"
    r"ResourceError|Waiver|Pending|DeviceLost) \("
)
PIECE = 500
QUIET = 120


def no_core():
    # A core limit of 1 byte makes the kernel skip a piped core handler too.
    resource.setrlimit(resource.RLIMIT_CORE, (1, 1))


def statuses(path):
    """The cases a run started, in order, each with its status or None."""
    seen = []
    with open(path, errors="replace") as f:
        for ln in f:
            m = CASE.match(ln)
            if m:
                seen.append([m.group(1), None])
                continue
            m = STATUS.match(ln)
            if m and seen and seen[-1][1] is None:
                seen[-1][1] = m.group(1)
    return seen


def run_piece(deqp, out, number, cases):
    results = {}
    left = list(cases)
    attempt = 0
    while left:
        base = os.path.join(out, f"{number:05d}-{attempt}")
        with open(base + ".list", "w") as f:
            f.write("\n".join(left) + "\n")
        with open(base + ".out", "wb") as log:
            p = subprocess.Popen(
                [
                    "stdbuf",
                    "-oL",
                    "-eL",
                    deqp,
                    f"--deqp-caselist-file={base}.list",
                    f"--deqp-log-filename={base}.qpa",
                    "--deqp-log-images=disable",
                    "--deqp-log-shader-sources=disable",
                    "--deqp-watchdog=disable",
                    *os.environ.get("DEQP_ARGS", "").split(),
                ],
                cwd=os.path.dirname(deqp),
                preexec_fn=no_core,
                stdout=log,
                stderr=subprocess.STDOUT,
            )
            size, quiet, hung = 0, 0, False
            while p.poll() is None:
                time.sleep(1)
                now = os.path.getsize(base + ".out")
                quiet = 0 if now != size else quiet + 1
                size = now
                if quiet >= QUIET:
                    hung = True
                    p.kill()
                    p.wait()
        os.remove(base + ".qpa") if os.path.exists(base + ".qpa") else None
        seen = statuses(base + ".out")
        # deqp-vk runs the cases of a list in the order of its own tree.
        for name, status in seen:
            if status is not None:
                results[name] = status
        # deqp-vk also ends a run early by itself, with exit code 1, after a
        # case that lost the device, so the exit code does not say that the
        # list is done.
        if seen and seen[-1][1] is None:
            results[seen[-1][0]] = "Timeout" if hung else "Crash"
        elif not seen:
            # It stopped before the first case.
            results[left[0]] = "Timeout" if hung else "Crash"
        started = {name for name, _ in seen}
        left = [name for name in left if name not in started and name not in results]
        attempt += 1
    return results


def main(deqp, mustpass, out, jobs, groups):
    names = []
    for root, _, files in os.walk(mustpass):
        for name in sorted(files):
            if name.endswith(".txt"):
                with open(os.path.join(root, name)) as f:
                    names += [ln.strip() for ln in f if ln.startswith("dEQP-")]
    for spec in groups:
        group, prefixes = spec.split("=")
        prefixes = tuple(prefixes.split(","))
        cases = sorted(set(n for n in names if n.startswith(prefixes)))
        if not re.fullmatch(r"[a-z_0-9]+", group) or not os.path.isabs(out) or out == "/":
            sys.exit(f"shimrun.py: refusing the group {group!r} under {out!r}")
        gdir = os.path.join(out, group)
        # The outputs of an earlier run of the group would be counted again.
        shutil.rmtree(gdir, ignore_errors=True)
        os.makedirs(gdir)
        size = max(1, min(PIECE, -(-len(cases) // jobs)))
        pieces = [cases[i : i + size] for i in range(0, len(cases), size)]
        start = time.time()
        results = {}
        with concurrent.futures.ThreadPoolExecutor(jobs) as pool:
            for r in pool.map(lambda a: run_piece(deqp, gdir, a[0], a[1]), enumerate(pieces)):
                results.update(r)
        with open(os.path.join(out, group + ".results"), "w") as f:
            for name in cases:
                f.write(f"{name} {results.get(name, 'NotRun')}\n")
        count = {}
        for name in cases:
            s = results.get(name, "NotRun")
            count[s] = count.get(s, 0) + 1
        print(f"{group}: {len(cases)} cases in {time.time() - start:.0f} s: {sorted(count.items())}", flush=True)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2], sys.argv[3], int(sys.argv[4]), sys.argv[5:])
