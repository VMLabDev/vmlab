#!/bin/sh
# The clock of the guest, and the CPU time of each process.
set -eu
date +%s
ps -axo pid,time,comm
