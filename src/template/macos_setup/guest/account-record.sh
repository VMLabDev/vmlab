#!/bin/sh
# The record of the administrator $1. The SEP model keeps no keys, so
# sysadminctl and passwd cannot set a password on this machine (card #3002).
# This script can run twice.
set -eu
u=/Users/$1
dscl . -create "$u"
dscl . -create "$u" AuthenticationAuthority ';ShadowHash;HASHLIST:<SALTED-SHA512-PBKDF2>'
dscl . -create "$u" UniqueID 501
dscl . -create "$u" PrimaryGroupID 20
dscl . -create "$u" UserShell /bin/zsh
dscl . -create "$u" NFSHomeDirectory "$u"
dscl . -create "$u" RealName "$1"
dscl . -merge /Groups/admin GroupMembership "$1"
