#!/bin/sh
# The runs of card #3124, one after another: two at once would measure each
# other. About 12 minutes a round. `sweep.sh <file> [rounds]`: the output goes
# to the file.
set -eu
out=${1:?the output file}
rounds=${2:-1}
cd "$(dirname "$0")"
run() { ./target/release/sharedcache store "$@" >>"$out"; }
: >"$out"
round=1
while [ "$round" -le "$rounds" ]; do
    echo "round $round" >>"$out"
    for phase in boot login; do
        # The whole phase, the design of the report.
        run phase=$phase
        for lag in spread storm; do
            for lock in fine publish big; do
                run phase=$phase lag=$lag lock=$lock part=0.15
            done
            run phase=$phase lag=$lag stores=2 part=0.15
        done
        run phase=$phase stores=8 part=0.15
        for speed in 2 4; do
            run phase=$phase lag=storm speed=$speed part=0.3
        done
    done
    # A boot in which nothing is saved: each first request compiles.
    for lock in fine publish big; do run phase=boot new=0.84 lock=$lock part=0.15; done
    # A region that is too small: parts are dropped all the time. `grace=0`
    # must report WRONG above 0.
    for grace in 1 0; do run phase=login region=80 hold=5000 grace=$grace part=0.15; done
    round=$((round + 1))
done
./target/release/sharedcache patch seconds=2 rate=0,15000,100000,1000000 >>"$out" 2>&1
echo done >>"$out"
