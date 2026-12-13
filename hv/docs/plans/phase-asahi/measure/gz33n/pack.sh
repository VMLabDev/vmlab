#!/usr/bin/env bash
# GZ33n (#2244): b2244-pack.sh <out.txt.gz> <results .txt>...: the `@R`, `@T`, `@S`, `@K`, `@N`, `@C` and `@H` lines of the runs into one gzip file, the `@H` lines at the level INFO that are not channel errors left out (as GZ31 did).
set -eu
out=$1
shift
cat "$@" | python3 -c '
import json, sys
for line in sys.stdin:
    if line.startswith("@H "):
        parts = line.split(" ", 2)
        try:
            m = json.loads(parts[2])
        except (ValueError, IndexError):
            sys.stdout.write(line)
            continue
        if m.get("level") == "INFO" and "channel error" not in m.get("message", ""):
            continue
        sys.stdout.write(line)
    elif line[:3] in ("@R ", "@T ", "@S ", "@K ", "@N ", "@C "):
        sys.stdout.write(line)
' | gzip -9 > "$out"
