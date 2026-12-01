#!/bin/bash
# card 1441: the headless Wayland host inside the container (pixman: no GPU).
set -eu
export WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 XDG_RUNTIME_DIR=/run/user/0
setsid nohup sway ${SWAY_DEBUG:+-d} -c /c1441/sway.cfg > /out/sway.log 2>&1 < /dev/null &
sleep 3
ls /run/user/0
