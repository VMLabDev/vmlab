#!/bin/sh
# Print the place and size of the front window of the program $2 on the
# screen of the user $1: x, y, width and height. The code is 1 without one.
set -eu
launchctl asuser "$(id -u "$1")" sudo -u "$1" osascript -l JavaScript -e '
ObjC.import("CoreGraphics");
function run(argv) {
    const seen = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo(1, 0))) || [];
    for (const window of seen) {
        const at = window.kCGWindowBounds;
        if (window.kCGWindowOwnerName === argv[0] && window.kCGWindowLayer === 0
            && at.Width > 100 && at.Height > 60) {
            return [at.X, at.Y, at.Width, at.Height].map(Math.round).join(" ");
        }
    }
    return "none";
}' "$2" | grep -E '^-?[0-9]+ -?[0-9]+ [0-9]+ [0-9]+$'
