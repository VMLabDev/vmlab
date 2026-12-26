#!/bin/sh
# Count the problem reports about the window server by their type, and remove
# them: macOS would show the last one on the desktop of a later login (card
# #3050). 309 is an end of its own, 409 one by the watchdog. Nothing else of
# a report is printed.
set -eu
d=/Library/Logs/DiagnosticReports
[ -d $d ] || exit 0
find $d -name 'WindowServer[-_]*.ips' -exec head -n 1 {} \; |
    sed -n 's/.*"bug_type":"\([0-9]*\)".*/\1/p' | sort | uniq -c
find $d -name 'WindowServer[-_]*' -delete
[ -z "$(find $d -name 'WindowServer[-_]*')" ]
