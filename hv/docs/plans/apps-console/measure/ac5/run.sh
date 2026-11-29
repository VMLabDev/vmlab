#!/bin/bash
# run.sh <lab dir> <vmlab-agent.exe> <ivshmem dir> <results dir>: the AC5 run
# of the capture helper on a Windows guest whose vmlab-hv has the window
# device (hv-launch.py). It copies the agent beside the installed one, installs
# the IVSHMEM driver alone, gives the console a logged-on standard user, and
# runs `vmlab-agent --app-console-probe` (as SYSTEM, through vmlab exec) for
# three programs, reading the region from the host (region.py) while each
# runs. Run it with vmlab on PATH, as for `vmlab up`.
set -eu
lab=${1:-}; exe=${2:-}; drivers=${3:-}; results=${4:-}
for p in "$lab" "$exe" "$drivers" "$results"; do case "$p" in ""|/) echo "usage: run.sh <lab dir> <vmlab-agent.exe> <ivshmem dir> <results dir>" >&2; exit 2;; esac; done
here=$(cd "$(dirname "$0")" && pwd)
desktop=$here/../../../../../../guest/win3d/tests/guest/Set-TestDesktop.ps1
vm=${AC5_VM:-win}
mkdir -p "$results"
results=$(cd "$results" && pwd)
cd "$lab"
name=$(sed -n 's/^lab "\([^"]*\)".*/\1/p' vmlab.wcl | head -n 1)
ps() { vmlab exec --timeout "${2:-600}" "$vm" -- powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$1" | tr -d '\r'; }
if [ "${AC5_SKIP_PREPARE:-0}" != 1 ]; then
    ps 'New-Item -ItemType Directory -Force C:\ac5\ivshmem | Out-Null' 120
    for f in ivshmem.inf ivshmem.cat ivshmem.sys; do vmlab cp "$drivers/$f" "$vm:C:/ac5/ivshmem/$f"; done
    vmlab cp "$here/../install-ivshmem.ps1" "$vm:C:/ac5/ivshmem/install-ivshmem.ps1"
    vmlab cp "$desktop" "$vm:C:/ac5/Set-TestDesktop.ps1"
    ps '& C:\ac5\ivshmem\install-ivshmem.ps1' | tee "$results/driver.txt"
    vmlab exec --timeout 1200 "$vm" -- powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass \
        -File 'C:\ac5\Set-TestDesktop.ps1' -UserName ac5 -Password 'Ac5-console-1!' -Reboot | tr -d '\r' || true
    sleep 60
    for _ in $(seq 1 90); do vmlab exec --timeout 20 "$vm" -- cmd.exe /c ver >/dev/null 2>&1 && break; sleep 10; done
fi
vmlab cp "$exe" "$vm:C:/ac5/vmlab-agent.exe"
ps '"console user: " + (Get-CimInstance Win32_ComputerSystem).UserName; "windows: " + (Get-CimInstance Win32_OperatingSystem).Version' 120 | tee "$results/guest.txt"
pid=$(pgrep -u "$(id -u)" -f "vmlab-hv.*--machine.*$name" | head -n 1 || true)
[ -n "$pid" ] || { echo "run.sh: no vmlab-hv of lab $name" >&2; exit 1; }
# probe <tag> <seconds> <snapshot after> <program and arguments...>
probe() {
    local tag=$1 seconds=$2 after=$3; shift 3
    local options=()
    if [ "${1:-}" = --focus-cycle ]; then options=("$1" "$2"); shift 3; fi
    vmlab exec --timeout $((seconds + 60)) "$vm" -- 'C:\ac5\vmlab-agent.exe' --app-console-probe \
        --seconds "$seconds" --close "${options[@]}" -- "$@" 2>&1 | tr -d '\r' > "$results/$tag-probe.jsonl" &
    local job=$!
    sleep "$after"
    python3 "$here/region.py" --pid "$pid" --out "$results/$tag" > "$results/$tag-region.json" || true
    wait "$job" || echo "probe $tag: exit $?" >> "$results/$tag-probe.jsonl"
    python3 "$here/region.py" --pid "$pid" --out "$results/$tag-after" > "$results/$tag-after-region.json" || true
}
# clicks <seconds>: move the pointer over the guest desktop and click an empty
# place of it, once a second, so that the guest has recent real input.
clicks() {
    for i in $(seq 1 "$1"); do
        vmlab vm mouse-move "$vm" $((600 + i % 5 * 40)) 600 >/dev/null 2>&1 || true
        vmlab vm click "$vm" 900 650 >/dev/null 2>&1 || true
        sleep 1
    done
}
probe charmap 35 15 charmap.exe
clicks 30 &
clicker=$!
probe two 30 15 --focus-cycle 8 -- powershell.exe -NoProfile -WindowStyle Hidden -Command 'Start-Process charmap.exe; Start-Process winver.exe; Start-Sleep 60'
wait "$clicker" || true
probe notepad 40 15 notepad.exe
ls -l "$results"
