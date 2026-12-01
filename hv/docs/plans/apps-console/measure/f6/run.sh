#!/bin/bash
# card 1449: F6 inside the container: the lab of C8 without a GPU, prepared,
# then sway with a seat that holds only vkbd.py's keyboard. Two keys proofs
# on the fresh profile: hello42 alone (f6-plain), then Escape and hello42
# (f6-esc), with a new program each.
set -eu
/c1441/mklab.sh /labs/std std nogpu
python3 /c1441/drive.py prepare /labs/std > /out/prepare.log 2>&1
tail -1 /out/prepare.log
# the first logon finishes, and Windows opens the Start menu by itself
sleep 120
(cd /labs/std && vmlab vm screenshot win /out/f6-idle.png)
pgrep -x sway >/dev/null || /c1441/sway.sh
VKBD_NO_POINTER=1 /c1441/kbd.sh
for t in plain esc; do
  rc=0
  python3 /c1441/drive.py keys /labs/std "f6-$t" ${t/plain/} > "/out/f6-$t.log" 2>&1 || rc=$?
  grep -E "seats|typed.txt:|KEYS|app run exited" "/out/f6-$t.log"
  echo "keys-$t-exit=$rc"
done
