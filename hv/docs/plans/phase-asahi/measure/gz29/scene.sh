#!/bin/sh
# GZ29: the step that builds gz29-scene inside the Fedora guest against
# Fedora's Vulkan loader, after the step that installs the packages of
# rpms.sh. Given as a step: step.sh <n> sh "$(cat scene.sh)".
set -eu
src=/var/tmp/gz11c/rpms
w=/var/tmp/gz29
rm -rf "$w"
mkdir -p "$w"
for stage in vert frag comp; do
	glslangValidator -V --target-env vulkan1.1 --vn "gz29_scene_$stage" \
		-o "$w/gz29-scene.$stage.h" "$src/gz29-scene.$stage" >/dev/null
done
gcc -O2 -Wall -Werror -I"$w" -o /usr/local/bin/gz29-scene "$src/gz29-scene.c" -lvulkan
ldd /usr/local/bin/gz29-scene | grep -E 'vulkan|libc\.'
rpm -q mesa-vulkan-drivers vulkan-loader mesa-filesystem
ls /usr/share/vulkan/icd.d
