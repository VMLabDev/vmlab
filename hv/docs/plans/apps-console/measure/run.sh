#!/bin/bash
# run.sh <lab dir> <tag> <seconds> [mover options] -- [capture options]
#
# One measurement on a VM that prepare.sh made ready: the mover and the
# capture program run in the console session as the user `spike` (scheduled
# tasks with an interactive principal, start-in-console.ps1), and the host
# reader maps the region of the VM's vmlab-hv.
# Writes <tag>-guest.json, <tag>-host.json and <tag>-mover.txt into
# $SPIKE_RESULTS (default: results/ beside this script).
set -eu
lab=${1:-}; tag=${2:-}; seconds=${3:-}
case "$lab$tag$seconds" in ""|*" "*) echo "usage: run.sh <lab dir> <tag> <seconds> [mover options] -- [capture options]" >&2; exit 2;; esac
shift 3
mover=(); while [ $# -gt 0 ] && [ "$1" != -- ]; do mover+=("$1"); shift; done
[ $# -gt 0 ] && shift
capture=("$@")
here=$(cd "$(dirname "$0")" && pwd)
results=${SPIKE_RESULTS:-$here/results}
reader=${SPIKE_READER:-$here/reader/target/release/reader}
vm=${SPIKE_VM:-win}
user=spike
mkdir -p "$results"
cd "$lab"
name=$(sed -n 's/^lab "\([^"]*\)".*/\1/p' vmlab.wcl | head -n 1)
pid=$(pgrep -u "$(id -u)" -f "vmlab-hv.*--machine.*$name" | head -n 1 || true)
[ -n "$pid" ] || { echo "run.sh: no vmlab-hv of lab $name" >&2; exit 1; }
work=$(mktemp -d)
case "$work" in ""|/) exit 1;; esac
trap 'rm -rf -- "$work"' EXIT
printf 'C:\\spike\\capture.exe mover --seconds %s %s > C:\\spike\\out\\%s-mover.txt 2>&1\r\n' \
    "$((seconds + 30))" "${mover[*]:-}" "$tag" > "$work/mover.cmd"
printf 'C:\\spike\\capture.exe capture --seconds %s --out C:\\spike\\out\\%s.json %s > C:\\spike\\out\\%s-capture.txt 2>&1\r\n' \
    "$seconds" "$tag" "${capture[*]:-}" "$tag" > "$work/capture.cmd"
vmlab cp "$work/mover.cmd" "$vm:C:/spike/mover.cmd"
vmlab cp "$work/capture.cmd" "$vm:C:/spike/capture.cmd"
vmlab cp "$here/start-in-console.ps1" "$vm:C:/spike/start-in-console.ps1"
task() {
    vmlab exec --timeout 60 "$vm" -- powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass \
        -File 'C:\spike\start-in-console.ps1' -Name "spike-$1" -Path "C:\\spike\\$1.cmd" -User "$user"
}
task mover
sleep 5
# SPIKE_READER=none: a machine without the region (capture --memory); no host side.
if [ "$reader" = none ]; then
    task capture
    sleep "$((seconds + 10))"
    echo '{}' > "$results/$tag-host.json"
else
    "$reader" --pid "$pid" --seconds "$((seconds + 10))" --out "$results/$tag-host.json" > /dev/null &
    reader_pid=$!
    sleep 1
    task capture
    wait "$reader_pid"
fi
sleep 5
for _ in $(seq 1 30); do
    vmlab exec --timeout 20 "$vm" -- cmd.exe /c "if exist C:\\spike\\out\\$tag.json (exit 0) else (exit 1)" >/dev/null 2>&1 && break
    sleep 2
done
vmlab exec --timeout 60 "$vm" -- cmd.exe /c "type C:\\spike\\out\\$tag.json" | tr -d '\r' > "$results/$tag-guest.json" || true
vmlab exec --timeout 60 "$vm" -- cmd.exe /c "type C:\\spike\\out\\$tag-capture.txt" | tr -d '\r' > "$results/$tag-capture.txt" || true
for _ in $(seq 1 40); do
    vmlab exec --timeout 20 "$vm" -- cmd.exe /c "findstr mover_frames C:\\spike\\out\\$tag-mover.txt" >/dev/null 2>&1 && break
    sleep 2
done
vmlab exec --timeout 60 "$vm" -- cmd.exe /c "type C:\\spike\\out\\$tag-mover.txt" | tr -d '\r' > "$results/$tag-mover.txt" || true
echo "guest: $(cat "$results/$tag-guest.json")"
echo "host:  $(cat "$results/$tag-host.json")"
