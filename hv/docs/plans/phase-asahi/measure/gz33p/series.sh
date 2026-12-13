#!/bin/bash
# GZ33p (#2248): b2248-series.sh: the reruns of GZ33p in a row: the two cases at the base of #2242 (9a2aa4b88) and the 12 cases of T8 at next (0ed89f10a), each with the .qpa print widened to 600 lines (b2248-tail600.patch) and no other change.
set -eu
b=/home/vmlab/src/stc/b2248
s=/home/vmlab/src/stc
cd "$b"
"$s/b2248-setup.sh" 9a2aa4b88 "$s/b2248-tail600.patch"
"$s/b2248-rerun.sh" names-two.txt base-two
"$s/b2248-setup.sh" 0ed89f10a "$s/b2248-tail600.patch"
"$s/b2248-rerun.sh" names-lot.txt next-lot
echo series done >> "$b/reruns.txt"
