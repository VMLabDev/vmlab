#!/bin/bash
# The measurements of the phase 3c design, one after another, one VM at a
# time, from a work folder B that holds `plain` and `probe` (checkouts of
# the card, `probe` with probe.patch applied), their release builds in
# target-plain and target-probe, and ipraw (../../phase-3e-aarch64-jit/measure/ipraw.c).
# usage: rows.sh <B>
set -u
B=$1
M=$B/plain/hv/docs/plans/phase-3c-riscv64-speed/measure
OUT=$B/out
mkdir -p "$OUT"
PROBE='date +%s; i=0; while [ $i -lt 400 ]; do /bin/true; i=$((i+1)); done; date +%s; i=0; while [ $i -lt 200 ]; do ls / >/dev/null; i=$((i+1)); done; date +%s'
QCPU='rv64,h=off,zbc=off,zfa=off,zawrs=off,zicbom=off,zicbop=off,zicboz=off,sstc=off,svadu=off,svvptc=off,zihintntl=off,sv57=off,sdtrig=off'
cd "$B/plain/hv"
# M1: the bench pin of #1205 (no --cpus), the plain release build, three repeats.
for g in debian-13 fedora-42 ubuntu-24.04; do
  python3 bench/run.py --backend vmlab-hv --arch riscv64 --vcpus 1 --repeats 3 --guest $g \
    --suite boot --timeout-scale 3 --hv-bin "$B/target-plain/release/vmlab-hv" --probe "$PROBE" \
    > "$OUT/m1-hv-$g.log" 2>&1
done
# M2: QEMU with the CPU of M2, the same probe, one repeat each.
for g in debian-13 fedora-42 ubuntu-24.04; do
  python3 bench/run.py --backend qemu --arch riscv64 --vcpus 1 --repeats 1 --guest $g \
    --suite boot --qemu-cpu "$QCPU" --probe "$PROBE" > "$OUT/m2-qemu-$g.log" 2>&1
done
# W: the probe build, sampled, one run per template.
cd "$B/probe/hv"
for g in debian-13 fedora-42 ubuntu-24.04; do
  bash "$M/drive.sh" "$B/probe/hv" "$B/target-probe/release/vmlab-hv" "$B/ipraw" "$OUT/w" $g 1
done
echo ROWS-DONE > "$OUT/done"
