#!/bin/bash
# One sampled riscv64 run of the phase 3c design: bench/run.py's boot suite
# (the pin of #1205: no --cpus) on GUEST, then the fork-and-exec probe, with
# ipraw on the vCPU threads of the whole run.
# usage: drive.sh <checkout of hv> <vmlab-hv binary> <ipraw binary> <out dir> <guest> [vcpus]
# check-shell-paths: no-errexit the sampler and the bench end with their own codes, which are recorded
set -u
HV=$1 BIN=$2 IPRAW=$3 OUT=$4 GUEST=$5 VCPUS=${6:-1}
mkdir -p "$OUT"
# 400 runs of /bin/true and 200 of ls (libc, libselinux, libpcre2 mapped
# at new addresses in each process), with the guest's time at each mark.
PROBE='date +%s; i=0; while [ $i -lt 400 ]; do /bin/true; i=$((i+1)); done; date +%s; i=0; while [ $i -lt 200 ]; do ls / >/dev/null; i=$((i+1)); done; date +%s'
cd "$HV"
python3 bench/run.py --backend vmlab-hv --arch riscv64 --vcpus "$VCPUS" --repeats 1 \
  --guest "$GUEST" --suite boot --keep --timeout-scale 3 --hv-bin "$BIN" \
  --probe "$PROBE" > "$OUT/$GUEST-$VCPUS.log" 2>&1 &
bench=$!
pid=
for _ in $(seq 120); do
  for p in $(pgrep -f "$BIN"); do
    [ "$(cat /proc/$p/comm 2>/dev/null)" = vmlab-hv ] && pid=$p
  done
  [ -n "$pid" ] && break
  sleep 1
done
echo "vmlab-hv pid=$pid start=$(date +%s)" >> "$OUT/$GUEST-$VCPUS.marks"
sleep 2
IPCOMM=vcpu- IPRAW="$OUT/$GUEST-$VCPUS.raw" "$IPRAW" "$pid" 3600 > "$OUT/$GUEST-$VCPUS.hist" 2>&1
wait $bench
echo "bench exit=$? end=$(date +%s)" >> "$OUT/$GUEST-$VCPUS.marks"
run=$(ls -td bench/run/*-riscv64-smp"$VCPUS"-r1 2>/dev/null | head -1)
[ -n "$OUT" ] && [ -d "$OUT" ] || exit 1
[ -n "$run" ] && [ -d "$run" ] || exit 1
cp "$run/stderr.log" "$OUT/$GUEST-$VCPUS.stderr" 2>/dev/null
cp "$run/result.json" "$OUT/$GUEST-$VCPUS.result.json" 2>/dev/null
