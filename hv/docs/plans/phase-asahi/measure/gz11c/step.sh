#!/bin/bash
# GZ11c: give the running test one step and wait for its answer.
#   step.sh <n> sh '<script>' | step.sh <n> shot | step.sh <n> quit
set -eu
export XDG_RUNTIME_DIR=/run/user/$(id -u)
b=${GZ11C_WORK:-/home/vmlab/src/stc/b1834}
unit=gz11c-${b##*/b}
c=$b/cmd
n=$1 kind=$2
case "$kind" in
sh) printf '%s\n' "$3" > "$c/$n.sh.part"; mv "$c/$n.sh.part" "$c/$n.sh" ;;
shot | quit) : > "$c/$n.$kind" ;;
*) exit 2 ;;
esac
for _ in $(seq 1 ${WAIT:-500}); do
	[ -e "$c/$n.out" ] && { cat "$c/$n.out"; exit 0; }
	systemctl --user is-active -q "$unit" || { echo "the test ended"; tail -n 40 "$b/test.log"; exit 1; }
	sleep 1
done
echo "no answer yet"
