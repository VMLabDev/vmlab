#!/bin/sh
# GZ11c L7: build the GZ11 scene inside the Fedora guest against Fedora's
# libraries, as a Wayland client, after the step that installs the packages
# of rpms.sh, and the scene of GZ20 beside it (gz20-scene). Given as a step: step.sh <n> sh "$(cat scene.sh)".
set -eu
src=/var/tmp/gz11c/rpms
w=/var/tmp/gz11c/scene
rm -rf "$w"
mkdir -p "$w"
xml=/usr/share/wayland-protocols/stable/xdg-shell/xdg-shell.xml
wayland-scanner client-header "$xml" "$w/xdg-shell-client-protocol.h"
wayland-scanner private-code "$xml" "$w/xdg-shell-protocol.c"
gcc -O2 -Wall -Werror -DGZ11_WAYLAND -I"$w" -o /usr/local/bin/gz11-scene \
	"$src/gz11-scene.c" "$w/xdg-shell-protocol.c" \
	$(pkg-config --cflags --libs egl glesv2 wayland-client wayland-egl)
# GZ20: the proof scene of GS2 from the same source, OpenGL ES 3.2.
gcc -O2 -Wall -Werror -DGZ11_WAYLAND -DGZ20 -I"$w" -o /usr/local/bin/gz20-scene \
	"$src/gz11-scene.c" "$w/xdg-shell-protocol.c" \
	$(pkg-config --cflags --libs egl glesv2 wayland-client wayland-egl)
ldd /usr/local/bin/gz11-scene | grep -E 'EGL|GLES|wayland|libc\.'
rpm -q mesa-libEGL mesa-dri-drivers
