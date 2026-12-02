#!/bin/bash
# The measurements of the phase 3c design, one after another, one VM at a
# time (each launch waits for a slot under the host's cap), from a work folder B that holds `plain` and `probe` (checkouts of
# the card, `probe` with probe.patch applied), their release builds in
# target-plain and target-probe, and ipraw (../../phase-3e-aarch64-jit/measure/ipraw.c).
# usage: rows.sh <B>
# check-shell-paths: no-errexit a failed run is kept in its log and the next one still runs
set -u
B=$1
M=$B/plain/hv/docs/plans/phase-3c-riscv64-speed/measure
OUT=$B/out
mkdir -p "$OUT"
PROBE='date +%s; i=0; while [ $i -lt 400 ]; do /bin/true; i=$((i+1)); done; date +%s; i=0; while [ $i -lt 200 ]; do ls / >/dev/null; i=$((i+1)); done; date +%s'
QCPU='rv64,h=off,zbc=off,zfa=off,zawrs=off,zicbom=off,zicbop=off,zicboz=off,sstc=off,svadu=off,svvptc=off,zihintntl=off,sv57=off,sdtrig=off'
# The host's cap of project VMs (bench/lib.py require_vm_slots): wait
# for a free slot before each launch, never raise the cap.
wait_slot() {
  until python3 -c "import sys; sys.path.insert(0, '$B/plain/hv/bench'); import lib; sys.exit(len(lib.project_vm_pids()) >= 4)"; do sleep 20; done
}
# W: the probe build, sampled, one run per template (SKIP_W=1: not again).
cd "$B/probe/hv"
[ "${SKIP_W:-0}" = 1 ] || for g in debian-13 fedora-42 ubuntu-24.04; do
  wait_slot
  bash "$M/drive.sh" "$B/probe/hv" "$B/target-probe/release/vmlab-hv" "$B/ipraw" "$OUT/w" $g 1
done
# A launch that lost its slot to another card between wait_slot and the
# bench's own check (the core choice samples the host for seconds) is run
# again: run_slot <log> <command...>
run_slot() {
  local log=$1
  shift
  # A run that already ended well is kept (rows.sh run again after a stop).
  grep -q "probe exited 0" "$log" 2>/dev/null && return 0
  for _ in $(seq 60); do
    wait_slot
    "$@" > "$log" 2>&1
    grep -q "need 1 VM slots" "$log" || return 0
    sleep 30
  done
}
cd "$B/plain/hv"
# M1: the bench pin of #1205 (no --cpus), the plain release build, three repeats.
for g in debian-13 fedora-42 ubuntu-24.04; do
  for r in 1 2 3; do
    run_slot "$OUT/m1-hv-$g-$r.log" python3 bench/run.py --backend vmlab-hv --arch riscv64 \
      --vcpus 1 --repeats 1 --guest $g --suite boot --timeout-scale 3 \
      --hv-bin "$B/target-plain/release/vmlab-hv" --probe "$PROBE"
  done
done
# M2: QEMU with the CPU of M2, the same probe, one repeat each.
for g in debian-13 fedora-42 ubuntu-24.04; do
  run_slot "$OUT/m2-qemu-$g.log" python3 bench/run.py --backend qemu --arch riscv64 --vcpus 1 \
    --repeats 1 --guest $g --suite boot --qemu-cpu "$QCPU" --probe "$PROBE"
done
echo ROWS-DONE > "$OUT/done"
