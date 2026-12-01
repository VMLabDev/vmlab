#!/bin/bash
# card 1441: lockrun.sh <std|w3d> <label>: the GPU phase under the flock of AMD1 (renderD129),
# waiting at most 60 minutes for it and holding it at most 29 minutes.
set -eu
W=/home/vmlab/src/stc/card-1441
t0=$(date +%s)
exec 9>/home/vmlab/src/stc/win3d-gpu-AMD1.lock
if ! flock -w 3600 9; then echo "lock: not got within 60 minutes"; exit 75; fi
echo "lock: got after $(( $(date +%s) - t0 )) s at $(date -Is)"
rc=0
timeout 1740 docker exec c1441 /c1441/gpuphase.sh "$1" "$2" || rc=$?
# the lab is down at the end of gpuphase; make sure even after a timeout
docker exec -w /labs/$1 c1441 vmlab down --force >/dev/null 2>&1 || true
echo "lock: released at $(date -Is), held $(( $(date +%s) - t0 )) s, phase rc=$rc"
journalctl -k --since "@$t0" 2>/dev/null | grep -iE "amdgpu|xid|gpu fault|ring .* timeout" | tail -5 || true
exit $rc
