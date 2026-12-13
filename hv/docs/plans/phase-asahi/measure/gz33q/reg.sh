#!/bin/bash
# GZ33q (#2252): reg.sh <tag>: the regression set of pick.sh on lavapipe, 50 cases a start of deqp-vk.
# check-shell-paths: no-errexit each run records its own exit status in reruns.txt
cd /home/vmlab/src/stc/b2252 || exit 1
GZ28_BATCH=50 ./rerun.sh reg-pipe.txt "$1-pipe" '' pipeline.monolithic
GZ28_BATCH=50 ./rerun.sh reg-clip.txt "$1-clip" '' clipping
