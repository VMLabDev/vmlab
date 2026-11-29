#!/usr/bin/env python3
"""Build the test corpus of cards C1 to C4 (DESIGN.md O1): riscv-tests
rv64ui, rv64um, rv64ua, rv64uc, rv64uf and rv64ud under the environment of C1
(corpus/env: no CSR beyond the FP ones, no trap), and riscv-arch-test I, M,
A, C, B (Zba, Zbb, Zbs), F and D without a trap handler. The F and D tests of
riscv-arch-test enable the FP unit with `RVTEST_FP_ENABLE()`, a CSR access to
`mstatus` that card C4 brings: the build takes that line out of a copy of the
source, and the lockstep starts them with FS on. Card C4 adds rv64mi and
rv64si of riscv-tests under their own environment (env/p: the trap vector,
PMP, the delegations and the switch to S-mode with `mret`).

The checkouts come from crates/vmlab-hv-lockstep/scripts/corpus.py
--fetch-only, pinned by commit (L6, L7). They and the binaries stay under
target/ and are never committed."""
import argparse
import json
import pathlib
import shutil
import subprocess

parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("target", type=pathlib.Path, help="the directory of the two checkouts, under target/")
args = parser.parse_args()
root = args.target.resolve()
if "target" not in root.parts:
    parser.error("corpus artifacts must be under target/")
crate = pathlib.Path(__file__).resolve().parents[1]
lockstep = crate.parent / "vmlab-hv-lockstep"
clang = shutil.which("clang")
if not clang or not shutil.which("ld.lld"):
    raise SystemExit("needs clang and ld.lld for --target=riscv64-unknown-elf")
compiler = [clang, "--target=riscv64-unknown-elf", "-fuse-ld=lld", "-Wno-unused-command-line-argument",
            "-mabi=lp64", "-mcmodel=medany", "-nostdlib", "-static", "-Wl,--no-relax"]
output = root / "bin-c1"
output.mkdir(exist_ok=True)
manifest = []
tests = root / "riscv-tests"
arch = root / "riscv-arch-test" / "riscv-test-suite"
jobs = []
for group, march in [("rv64ui", "rv64g"), ("rv64um", "rv64g"), ("rv64ua", "rv64g"), ("rv64uc", "rv64gc"),
                     ("rv64uf", "rv64g"), ("rv64ud", "rv64g")]:
    for source in sorted((tests / "isa" / group).glob("*.S")):
        flags = ["-march=" + march, "-I" + str(crate / "corpus/env"), "-I" + str(tests / "isa/macros/scalar"),
                 "-T" + str(tests / "env/p/link.ld")]
        jobs.append(("riscv-tests", group, source, flags))
# The `p` environment declares its two handlers weak, and a test that has one
# makes it global, which the assembler of clang refuses. A copy of the
# environment takes the handler's address from a macro instead: the handler
# where the test has one, else zero.
env = root / "env-c4"
(env / "p").mkdir(parents=True, exist_ok=True)
shutil.copy(tests / "env/encoding.h", env / "encoding.h")
header = (tests / "env/p/riscv_test.h").read_text()
for name in ("stvec_handler", "mtvec_handler"):
    weak = f".weak {name};"
    if weak not in header:
        raise SystemExit(f"riscv_test.h: no {weak}")
    header = header.replace(weak, "")
header = header.replace("la t5, mtvec_handler;", "MTVEC_HANDLER(t5);")
header = header.replace("la t0, stvec_handler;", "STVEC_HANDLER(t0);")
if "MTVEC_HANDLER(t5)" not in header or "STVEC_HANDLER(t0)" not in header:
    raise SystemExit("riscv_test.h: the handler loads moved")
(env / "p" / "riscv_test.h").write_text(header)
for group in ["rv64mi", "rv64si"]:
    for source in sorted((tests / "isa" / group).glob("*.S")):
        if (group, source.stem) == ("rv64mi", "breakpoint"):
            # It writes `tselect`, which traps on this hart (no Sdtrig, G2):
            # the model and the core fail it alike.
            continue
        flags = ["-march=rv64gc", "-I" + str(env / "p"), "-I" + str(tests / "isa/macros/scalar"),
                 "-T" + str(tests / "env/p/link.ld"), "-I" + str(tests / "isa")]
        jobs.append(("riscv-tests-handlers", group, source, flags))
copies = root / "src-c3"
copies.mkdir(exist_ok=True)
for group in ["I", "M", "A", "C", "B", "F", "D"]:
    for source in sorted((arch / "rv64i_m" / group / "src").glob("*.S")):
        if group in ("F", "D"):
            text = source.read_text()
            if "RVTEST_FP_ENABLE()" not in text:
                raise SystemExit(f"{source}: no RVTEST_FP_ENABLE()")
            copy = copies / group / source.name
            copy.parent.mkdir(exist_ok=True)
            copy.write_text(text.replace("RVTEST_FP_ENABLE()", ""))
            source = copy
        flags = ["-march=rv64gc_zba_zbb_zbs", "-I" + str(arch / "env"), "-I" + str(crate / "corpus/arch"),
                 "-T" + str(lockstep / "corpus/link.ld"), "-DTEST_CASE_1", "-DXLEN=64", "-DFLEN=64"]
        jobs.append(("riscv-arch-test", group, source, flags))
skipped = []
for suite, group, source, flags in jobs:
    if suite == "riscv-tests-handlers":
        # A test names its handlers through includes and defines: link with
        # both, and with zero for each that the link does not find.
        suite = "riscv-tests"
        dest = output / f"{suite}-{group}-{source.stem}.elf"
        handlers = {"MTVEC_HANDLER": "la r, mtvec_handler", "STVEC_HANDLER": "la r, stvec_handler"}
        for _ in range(3):
            defines = [f"-D{macro}(r)={body}" for macro, body in handlers.items()]
            built = subprocess.run([*compiler, *flags, *defines, str(source), "-o", str(dest)],
                                   capture_output=True, text=True)
            missing = [macro for macro, name in (("MTVEC_HANDLER", "mtvec_handler"), ("STVEC_HANDLER", "stvec_handler"))
                       if f"undefined symbol: {name}" in built.stderr]
            if built.returncode == 0 or not missing:
                break
            for macro in missing:
                handlers[macro] = "li r, 0"
    else:
        dest = output / f"{suite}-{group}-{source.stem}.elf"
        built = subprocess.run([*compiler, *flags, str(source), "-o", str(dest)], capture_output=True, text=True)
    if built.returncode != 0:
        # A test that needs what this environment leaves out (a trap
        # handler, the model's string output) does not build: it belongs to
        # a later card and is listed here.
        first = next((line for line in built.stderr.splitlines() if "error" in line), built.stderr[:200])
        skipped.append({"source": str(source), "error": first.strip()})
        dest.unlink(missing_ok=True)
        continue
    manifest.append({"path": str(dest), "suite": suite, "group": group, "source": str(source)})
(output / "manifest.json").write_text(json.dumps({"built": manifest, "skipped": skipped}, indent=2) + "\n")
for entry in skipped:
    print(f"not built: {pathlib.Path(entry['source']).name}: {entry['error']}")
print(f"built {len(manifest)} ELFs into {output}, {len(skipped)} not built")
