#!/bin/sh
# Whether the Dock and the Finder of the user $1 run.
set -eu
pgrep -u "$1" -x Dock
pgrep -u "$1" -x Finder
