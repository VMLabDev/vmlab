#!/bin/sh
# Turn the sleep of the guest off. It sleeps by itself, in the setup within
# 221 s, and nothing on the host wakes it (cards #2962, #3021, #3095). The
# settings stay on the disk. The code is 0 when the guest shows both.
set -eu
pmset -a disablesleep 1
pmset -a sleep 0 displaysleep 0 disksleep 0
pmset -g | awk '
    $1 == "SleepDisabled" { off = $2 }
    $1 == "sleep" { idle = $2 }
    END { exit !(off == "1" && idle == "0") }'
