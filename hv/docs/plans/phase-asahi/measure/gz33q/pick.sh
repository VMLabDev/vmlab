#!/bin/bash
# GZ33q (#2252): pick.sh: the regression set of the fix, the depth clamp and clip cases of pipeline.monolithic (no mesh shader) and of clipping.
set -eu
cd /home/vmlab/src/stc/b2252
c=assets/deqp/root/caselists
grep -i 'depth_clamp\|depth_clip\|negative_one' $c/pipeline.monolithic.txt | grep -v mesh_shader | grep -v depth_clip_enable_true_to_false > reg-pipe.txt
grep -i 'depth_clamp\|depth_clip\|clip_volume' $c/clipping.txt > reg-clip.txt
wc -l reg-pipe.txt reg-clip.txt
sed 's/\.[^.]*$//' reg-pipe.txt | sort | uniq -c | sort -rn | head; sed 's/\.[^.]*$//' reg-clip.txt | sort | uniq -c | sort -rn | head
