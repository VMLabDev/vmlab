#!/bin/bash
# card 1441: make both labs without a GPU and prepare them in the background.
set -eu
for v in std w3d; do
  /c1441/mklab.sh /labs/$v $v nogpu
  (cd /labs/$v && vmlab validate)
  setsid nohup bash -c "python3 /c1441/drive.py prepare /labs/$v > /out/prepare-$v.log 2>&1; echo exit=\$? >> /out/prepare-$v.log" >/dev/null 2>&1 < /dev/null &
done
sleep 2; cat /labs/w3d/vmlab.wcl
