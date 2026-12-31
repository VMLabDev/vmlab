#!/bin/sh
# Quit the program $2 of the user $1, as its menu would, and end it when it
# stays. The code is 0 when it is gone.
set -eu
launchctl asuser "$(id -u "$1")" sudo -u "$1" osascript -l JavaScript -e '
ObjC.import("AppKit");
function run(argv) {
    const all = $.NSWorkspace.sharedWorkspace.runningApplications;
    for (let i = 0; i < all.count; i++) {
        const one = all.objectAtIndex(i);
        if (ObjC.unwrap(one.localizedName) === argv[0]) one.terminate;
    }
}' "$2" || true
for try in 1 2 3 4 5 6 7 8 9 10; do
    pgrep -u "$1" -x "$2" >/dev/null || break
    sleep 1
done
pkill -u "$1" -x "$2" || true
rm -f /Users/Shared/vmlab.ppm
sleep 1
! pgrep -u "$1" -x "$2" >/dev/null
