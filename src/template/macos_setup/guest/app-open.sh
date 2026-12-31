#!/bin/sh
# Open the program $2 for the user $1, as the Dock would. With $3 it opens
# that folder, or with the word "picture" a small picture of our own.
set -eu
user=$1
program=$2
what=${3:-}
as() { launchctl asuser "$(id -u "$user")" sudo -u "$user" "$@"; }
if [ "$what" = picture ]; then
    what=/Users/Shared/vmlab.ppm
    awk 'BEGIN { print "P3 320 200 255"
        for (y = 0; y < 200; y++) for (x = 0; x < 320; x++)
            print int(x * 255 / 319), int(y * 255 / 199), 128 }' >"$what"
    chmod 644 "$what"
fi
if [ -n "$what" ]; then
    as open -a "$program" "$what"
else
    as open -a "$program"
fi
