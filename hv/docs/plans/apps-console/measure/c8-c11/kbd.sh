#!/bin/bash
# card 1441: the seat's keyboard of the headless sway, for the whole run
set -eu
export WAYLAND_DISPLAY=wayland-1 XDG_RUNTIME_DIR=/run/user/0
pkill -f "vkbd.py --serve" || true
rm -f /tmp/vkbd.fifo; mkfifo /tmp/vkbd.fifo
setsid nohup python3 /c1441/vkbd.py --serve /tmp/vkbd.fifo > /out/vkbd.log 2>&1 < /dev/null &
sleep 1; cat /out/vkbd.log
