#!/bin/bash
# rate.sh <lab dir> <capture.exe> <results dir> <tag>: the frame rate of the
# capture helper over the real BAR (AC5). The spike's mover (measure/capture,
# a 1920x1080 window redrawn at 60 Hz) runs as the program of an app session
# (`vmlab-agent --app-console-probe`); the host reads the mover's slot twice,
# 30 s apart (region.py), and the guest reads the helper's CPU time at the same
# two moments. Needs run.sh's preparation (driver, console user, the agent at
# C:\ac5). Run it with vmlab on PATH, as for `vmlab up`.
set -eu
lab=${1:-}; exe=${2:-}; results=${3:-}; tag=${4:-}
for p in "$lab" "$exe" "$results" "$tag"; do case "$p" in ""|/) echo "usage: rate.sh <lab dir> <capture.exe> <results dir> <tag>" >&2; exit 2;; esac; done
here=$(cd "$(dirname "$0")" && pwd)
vm=${AC5_VM:-win}
mkdir -p "$results"
results=$(cd "$results" && pwd)
cd "$lab"
name=$(sed -n 's/^lab "\([^"]*\)".*/\1/p' vmlab.wcl | head -n 1)
pid=$(pgrep -u "$(id -u)" -f "vmlab-hv.*--machine.*$name" | head -n 1)
vmlab cp "$exe" "$vm:C:/ac5/capture.exe"
cpu() {
    vmlab exec --timeout 60 "$vm" -- powershell.exe -NoProfile -NonInteractive -Command \
        'Get-CimInstance Win32_Process -Filter "Name=''vmlab-agent.exe''" | Where-Object { $_.CommandLine -match "--app-helper" } | ForEach-Object { ($_.KernelModeTime + $_.UserModeTime) / 1e7 }' | tr -d '\r' | head -n 1
}
vmlab exec --timeout 120 "$vm" -- 'C:\ac5\vmlab-agent.exe' --app-console-probe --seconds 55 --close \
    -- 'C:\ac5\capture.exe' mover --seconds 70 --pattern full 2>&1 | tr -d '\r' > "$results/$tag-probe.jsonl" &
probe=$!
sleep 15
cpu_a=$(cpu)
python3 "$here/region.py" --pid "$pid" --out "$results/$tag" --no-png > "$results/$tag-a.json"
sleep 30
cpu_b=$(cpu)
python3 "$here/region.py" --pid "$pid" --out "$results/$tag" --no-png > "$results/$tag-b.json"
wait "$probe" || true
python3 - "$results/$tag-a.json" "$results/$tag-b.json" "$cpu_a" "$cpu_b" <<'PY' | tee "$results/$tag-rate.json"
import json, sys
a, b = (json.load(open(p)) for p in sys.argv[1:3])
big = lambda r: max(r["live"], key=lambda s: s["width"] * s["height"])
sa, sb = big(a), big(b)
assert sa["window"] == sb["window"], "the mover's slot changed between the samples"
seconds = b["time"] - a["time"]
cpu = (float(sys.argv[4]) - float(sys.argv[3])) / seconds if sys.argv[3] and sys.argv[4] else None
print(json.dumps({"window": sa["window"], "size": [sb["width"], sb["height"]], "seconds": round(seconds, 2),
                  "frames": sb["seq"] - sa["seq"], "fps": round((sb["seq"] - sa["seq"]) / seconds, 2),
                  "helper_cores": None if cpu is None else round(cpu, 3)}))
PY
