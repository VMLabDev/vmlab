#!/bin/bash
# prepare.sh <lab dir> <ivshmem dir> <capture.exe>: make a running Windows VM
# of the lab ready for run.sh. Copies the capture program, installs the Red
# Hat IVSHMEM driver alone (install-ivshmem.ps1) and gives the console a
# logged-on standard user `spike` (guest/win3d's Set-TestDesktop.ps1, which
# reboots the guest once). Run it with vmlab on PATH, as for `vmlab up`.
set -eu
lab=${1:-}; drivers=${2:-}; exe=${3:-}
for p in "$lab" "$drivers" "$exe"; do case "$p" in ""|/) echo "usage: prepare.sh <lab dir> <ivshmem dir> <capture.exe>" >&2; exit 2;; esac; done
here=$(cd "$(dirname "$0")" && pwd)
desktop=${SPIKE_DESKTOP_SCRIPT:-$here/../../../../../guest/win3d/tests/guest/Set-TestDesktop.ps1}
vm=${SPIKE_VM:-win}
cd "$lab"
ps() { vmlab exec --timeout "${2:-600}" "$vm" -- powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass -Command "$1" | tr -d '\r'; }
ps 'New-Item -ItemType Directory -Force C:\spike\out, C:\spike\ivshmem | Out-Null' 120
vmlab cp "$exe" "$vm:C:/spike/capture.exe"
for f in ivshmem.inf ivshmem.cat ivshmem.sys; do vmlab cp "$drivers/$f" "$vm:C:/spike/ivshmem/$f"; done
vmlab cp "$here/install-ivshmem.ps1" "$vm:C:/spike/ivshmem/install-ivshmem.ps1"
vmlab cp "$desktop" "$vm:C:/spike/Set-TestDesktop.ps1"
# SPIKE_NO_DRIVER=1: a machine without the shared-memory device (runs with --memory only).
if [ "${SPIKE_NO_DRIVER:-0}" != 1 ]; then
    ps '& C:\spike\ivshmem\install-ivshmem.ps1'
    ps '& C:\spike\capture.exe probe'
fi
vmlab exec --timeout 1200 "$vm" -- powershell.exe -NoProfile -NonInteractive -ExecutionPolicy Bypass \
    -File 'C:\spike\Set-TestDesktop.ps1' -UserName spike -Password 'Spike-ac2-1!' -Reboot | tr -d '\r' || true
sleep 60
for _ in $(seq 1 90); do vmlab exec --timeout 20 "$vm" -- cmd.exe /c ver >/dev/null 2>&1 && break; sleep 10; done
ps '"console user: " + (Get-CimInstance Win32_ComputerSystem).UserName' 120
