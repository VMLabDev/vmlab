#!/usr/bin/env bash
# GZ33m (#2242): b2242-count.sh <results .txt>...: the results by kind of each file, and the cases that neither pass nor are NotSupported.
# check-shell-paths: no-errexit each file is counted, a missing one prints nothing
for f in "$@"; do
	echo "== $f"
	grep '^@R' "$f" | awk '{print $3}' | sort | uniq -c
	grep '^@R' "$f" | grep -v -E ' (Pass|NotSupported) ' | cut -c1-250
done
