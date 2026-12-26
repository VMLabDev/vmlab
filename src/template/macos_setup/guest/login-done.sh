#!/bin/sh
# Whether the console belongs to the user $1.
set -eu
[ "$(stat -f %Su /dev/console)" = "$1" ]
