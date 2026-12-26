#!/bin/sh
# The password of $1: dsimport, the guest's own tool for it, reads the record
# hash from the first line of the standard input.
set -eu
umask 077
read -r hash
t=$(mktemp)
[ -n "$t" ] || exit 1
trap 'rm -f "$t"' EXIT
printf '0x0A 0x5C 0x3A 0x2C dsRecTypeStandard:Users 2 dsAttrTypeStandard:RecordName %s\n%s:%s\n' \
    base64:dsAttrTypeNative:ShadowHashData "$1" "$hash" > "$t"
dsimport "$t" /Local/Default M
