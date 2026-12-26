#!/bin/sh
# The right password, the second line of the standard input, opens the
# account $1, a wrong one does not, and the user is an administrator. A
# password can start or end with a space.
set -eu
read -r hash
IFS= read -r password
dscl . -authonly "$1" "$password"
if dscl . -authonly "$1" "x$password"; then exit 1; fi
dsmemberutil checkmembership -U "$1" -G admin | grep -q 'is a member'
sync
