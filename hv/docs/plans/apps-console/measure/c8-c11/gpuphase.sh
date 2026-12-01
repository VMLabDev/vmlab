#!/bin/bash
# card 1441: gpuphase.sh <std|w3d> <label>: the lab with gpu { mode = "vulkan", host_gpu = "AMD1" },
# up, the console desktop, the Wayland proof, a guest screenshot, then down. Run under the GPU lock.
set -eu
v=$1; label=$2; lab=/labs/$v
/c1441/mklab.sh $lab $v gpu
cd $lab
echo "== up $(date -Is)"
vmlab up 2>&1 | tail -20
for i in $(seq 120); do vmlab status -v | grep -q "ready=yes" && break; sleep 5; done
vmlab status -v | tail -2
for i in $(seq 120); do vmlab exec --user SYSTEM win -- tasklist /fi "SESSION ne 0" /fo csv /nh 2>/dev/null | grep -q '"explorer.exe"' && break; sleep 5; done
echo "== guest GPU $(date -Is)"
vmlab exec --user SYSTEM win -- powershell.exe -NoProfile -Command "Get-CimInstance Win32_VideoController | Select-Object Name,Status | Format-Table -AutoSize | Out-String -Width 200" 2>&1 | tail -8
grep -aiE "venus|virgl|render|gpu" /root/.local/state/vmlab/labs/c1441-$v/vms/win/vmlab-hv.log 2>/dev/null | head -8 | cut -c1-250
/c1441/kbd.sh >/dev/null
echo "== proof $(date -Is)"
rc=0
python3 /c1441/drive.py proof $lab $label > /out/$label.log 2>&1 || rc=$?
grep -E "STEP|PROOF" /out/$label.log || true
vmlab vm screenshot win /out/$label/guest-end.png || true
echo "== down $(date -Is)"
vmlab down 2>&1 | tail -3
echo "proof-exit=$rc"
