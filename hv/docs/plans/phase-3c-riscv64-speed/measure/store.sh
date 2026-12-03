#!/bin/bash
# The proof of card C5 (DESIGN.md H4): one boot with the W2 probe, bench/run.py's
# boot suite (the pin of #1205: no --cpus), with the peak resident size of
# vmlab-hv (VmHWM, sampled every two seconds until it exits) and the last
# JIT line of its stderr.
# usage: store.sh <checkout of hv> <vmlab-hv binary> <out dir> <name> <guest> <store MiB, or - for the default> [vcpus]
# check-shell-paths: no-errexit the bench ends with its own code, which is recorded
set -u
HV=$1 BIN=$2 OUT=$3 NAME=$4 GUEST=$5 MIB=$6 VCPUS=${7:-1}
mkdir -p "$OUT"
PROBE='date +%s; i=0; while [ $i -lt 400 ]; do /bin/true; i=$((i+1)); done; date +%s; i=0; while [ $i -lt 200 ]; do ls / >/dev/null; i=$((i+1)); done; date +%s'
cd "$HV"
if [ "$MIB" != - ]; then
  export VMLAB_HV_JIT_STORE_MIB=$MIB
fi
python3 bench/run.py --backend vmlab-hv --arch riscv64 --vcpus "$VCPUS" --repeats 1 \
  --guest "$GUEST" --suite boot --keep --timeout-scale 3 --hv-bin "$BIN" \
  --probe "$PROBE" > "$OUT/$NAME.log" 2>&1 &
bench=$!
pid=
for _ in $(seq 300); do
  for p in $(pgrep -f "$BIN"); do
    [ "$(cat /proc/"$p"/comm 2>/dev/null)" = vmlab-hv ] && pid=$p
  done
  [ -n "$pid" ] && break
  kill -0 $bench 2>/dev/null || break
  sleep 1
done
peak=0
while [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; do
  hwm=$(awk '/^VmHWM/ {print $2}' /proc/"$pid"/status 2>/dev/null)
  [ -n "$hwm" ] && peak=$hwm
  sleep 2
done
wait $bench
echo "name=$NAME guest=$GUEST vcpus=$VCPUS store_mib=$MIB bench_exit=$? peak_kib=$peak" >> "$OUT/summary"
[ -n "$OUT" ] && [ -d "$OUT" ] || exit 1
run=$(ls -td bench/run/*-riscv64-smp"$VCPUS"-r1 2>/dev/null | head -1)
[ -n "$run" ] && [ -d "$run" ] || exit 1
cp "$run/stderr.log" "$OUT/$NAME.stderr" 2>/dev/null
cp "$run/result.json" "$OUT/$NAME.result.json" 2>/dev/null
