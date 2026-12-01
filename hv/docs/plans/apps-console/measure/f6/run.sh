#!/bin/bash
# card 1449: F6 inside the container: the lab of C8 without a GPU, prepared,
# then sway with a seat that holds only vkbd.py's keyboard, and the keys proof.
set -eu
/c1441/mklab.sh /labs/std std nogpu
python3 /c1441/drive.py prepare /labs/std > /out/prepare.log 2>&1
tail -2 /out/prepare.log
/c1441/sway.sh
VKBD_NO_POINTER=1 /c1441/kbd.sh
rc=0
python3 /c1441/drive.py keys /labs/std f6 > /out/f6.log 2>&1 || rc=$?
cat /out/f6.log
echo "keys-exit=$rc"
