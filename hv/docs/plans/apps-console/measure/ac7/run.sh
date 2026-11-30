#!/bin/bash
# run.sh <work dir> <vmlab> <vmlab-hv> <results dir>: the AC7 run of the mode
# `console` on helios. Run from the repository root of the card's checkout.
# It keeps everything of its own under <work dir>: a private supervisor
# (XDG_RUNTIME_DIR, XDG_STATE_HOME, XDG_CONFIG_HOME, XDG_DATA_HOME there, the
# template store linked read-only), the Windows agent of this checkout and the
# IVSHMEM driver as the guest assets, and the lab. It brings up a Windows 11
# guest with the window device, creates the account `ac7`, logs it on at the
# console through `autologon`, installs the IVSHMEM driver, measures the focus
# round trip through the broker with focus.py while the host clicks the guest
# desktop once a second, and destroys the lab and stops its supervisor.
set -eu
work=${1:-}; vmlab_bin=${2:-}; hv_bin=${3:-}; results=${4:-}
for p in "$work" "$vmlab_bin" "$hv_bin" "$results"; do
    case "$p" in ""|/) echo "usage: run.sh <work dir> <vmlab> <vmlab-hv> <results dir>" >&2; exit 2;; esac
done
here=$(cd "$(dirname "$0")" && pwd)
repo=$(pwd)
mkdir -p "$work"/{r,state,config/vmlab,data/vmlab,bin,assets/agent,lab} "$results"
work=$(cd "$work" && pwd); results=$(cd "$results" && pwd)
export XDG_RUNTIME_DIR=$work/r XDG_STATE_HOME=$work/state XDG_CONFIG_HOME=$work/config XDG_DATA_HOME=$work/data
export VMLAB_GUEST_ASSET_DIR=$work/assets
ln -sfn "$HOME/.local/share/vmlab/templates" "$work/data/vmlab/templates"
ln -sfn "$vmlab_bin" "$work/bin/vmlab"
export PATH=$work/bin:$PATH
printf 'import <vmlab-host.wcl>\nhost {\n  vmlab_hv = "%s"\n}\n' "$hv_bin" > "$work/config/vmlab/config.wcl"
[ -n "$work" ] && [ -d "$work" ] || exit 1
[ -n "$repo" ] && [ -d "$repo" ] || exit 1
rm -rf -- "$work/assets/agent/windows-x86_64"
cp -r "$repo/guest/dist/agent/windows-x86_64" "$work/assets/agent/windows-x86_64"
if [ ! -f "$work/assets/vdisplay-windows/x86_64/ivshmem/ivshmem.sys" ]; then
    "$here/../fetch-ivshmem.sh" "$work/assets/vdisplay-windows/x86_64/ivshmem"
fi
cd "$work/lab"
lab() {
    cat > vmlab.wcl <<WCL
import <vmlab.wcl>

// AC7: Windows 11 on vmlab-hv with the window device, 2D (WARP).
lab "ac7" {
  vm "win" {
    template      = "x86_64/windows-11@26100.1742.11#standard"
    cpus          = 4
    memory        = 8GiB
    secure_boot   = false
    window_device = true
    nic { nat = true }
$1
  }
}
WCL
}
cleanup() {
    vmlab destroy --force >/dev/null 2>&1 || vmlab destroy >/dev/null 2>&1 || true
    vmlab daemon stop >/dev/null 2>&1 || true
}
trap cleanup EXIT
lab ""
vmlab up 2>&1 | tee "$results/up1.txt"
for _ in $(seq 1 120); do vmlab exec --timeout 20 win -- cmd.exe /c ver >/dev/null 2>&1 && break; sleep 5; done
vmlab exec --user SYSTEM win -- net user ac7 'Ac7-console-1!' /add 2>&1 | tr -d '\r' | tee "$results/user.txt" || true
lab '    login "ac7" {
      user      = "ac7"
      password  = "Ac7-console-1!"
      autologon = true
    }'
# A changed declaration reaches a running machine at its next start, and
# `up` applies autologon after the start.
vmlab vm stop win 2>&1 | tee "$results/stop.txt"
vmlab up 2>&1 | tee "$results/up2.txt"
vmlab machine install-window-driver win 2>&1 | tr -d '\r' | tee "$results/driver.txt"
vmlab exec --user SYSTEM win -- powershell.exe -NoProfile -NonInteractive -Command \
    '"console user: " + (Get-CimInstance Win32_ComputerSystem).UserName; "windows: " + (Get-CimInstance Win32_OperatingSystem).Version' \
    2>&1 | tr -d '\r' | tee "$results/guest.txt"
# The lab daemon's socket (vmlab-hv's control socket has the same name, in
# the machine's directory below it).
sock=$XDG_RUNTIME_DIR/vmlab/labs/ac7/control.sock
[ -S "$sock" ] || { echo "run.sh: no lab socket at $sock" >&2; exit 1; }
# Recent real input, as K3 of the AC5 run needs for the foreground.
( for i in $(seq 1 90); do
      vmlab vm mouse-move win $((600 + i % 5 * 40)) 600 >/dev/null 2>&1 || true
      vmlab vm click win 900 650 >/dev/null 2>&1 || true
      sleep 1
  done ) &
clicker=$!
python3 "$here/focus.py" "$sock" win 30 -- powershell.exe -NoProfile -WindowStyle Hidden -Command \
    'Start-Process charmap.exe; Start-Process winver.exe; Start-Sleep 600' | tee "$results/focus.jsonl"
kill "$clicker" 2>/dev/null || true
