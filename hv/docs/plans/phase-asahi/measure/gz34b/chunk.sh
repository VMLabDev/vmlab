#!/usr/bin/env bash
# GZ34b (#2270): chunk.sh <name> <piece>: piece <piece> (from 0) of 12000 bytes of b2270/out/<name>.txt.gz, in base64.
set -eu
dd if="/home/vmlab/src/stc/b2270/out/$1.txt.gz" bs=12000 skip="$2" count=1 status=none | base64 -w0
